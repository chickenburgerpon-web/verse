import 'dart:async';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'transport.dart';

/// Local network transport: devices on the same Wi‑Fi find each other with
/// UDP broadcast beacons and talk over TCP.
///
/// Beacon (UDP, port [discoveryPort]): "VERSE-LAN1" + 8-byte random run id +
/// 2-byte TCP port. The side with the smaller run id connects. If the other
/// side keeps hearing beacons but no connection comes (one direction of
/// broadcast is blocked), it connects itself after a few beacons.
///
/// On TCP both sides first send their 8-byte run id, which removes duplicate
/// connections; then every link message is prefixed with its length (u32,
/// big-endian).
class Lan implements Transport {
  static const discoveryPort = 47801;
  static const preferredTcpPort = 47800;
  static const _magic = 'VERSE-LAN1';
  static const _beaconEvery = Duration(seconds: 3);

  /// Big writes are fine on TCP; this only sets the core's fragment size.
  static const mtu = 16 * 1024;
  static const _maxFrame = 1024 * 1024;

  /// Link ids from 1<<20 up, so they never collide with Bluetooth ones.
  static int _nextLink = 1 << 20;

  static const _android = MethodChannel('verse/lan');

  final _events = StreamController<LinkEvent>.broadcast();
  final Uint8List _runId = Uint8List.fromList(
      List.generate(8, (_) => Random.secure().nextInt(256)));

  ServerSocket? _server;
  RawDatagramSocket? _udp;
  Timer? _beaconTimer;
  final Map<int, _Conn> _links = {};

  /// Run ids we are connected or connecting to.
  final Set<String> _peers = {};

  /// Beacons heard from peers we are not linked with, by run id.
  final Map<String, int> _heard = {};

  @override
  String get name => 'Wi‑Fi';

  @override
  Stream<LinkEvent> get events => _events.stream;

  @override
  Future<void> start() async {
    if (_server != null) return;
    if (Platform.isAndroid) {
      // Android drops broadcast packets unless the app holds a multicast lock.
      try {
        await _android.invokeMethod('acquire');
      } on PlatformException catch (e) {
        debugPrint('multicast lock: $e');
      }
    }
    try {
      _server = await ServerSocket.bind(InternetAddress.anyIPv4, preferredTcpPort, shared: false);
    } on SocketException {
      _server = await ServerSocket.bind(InternetAddress.anyIPv4, 0);
    }
    _server!.listen((s) => _accept(s, initiator: false, peerKey: null));
    try {
      _udp = await RawDatagramSocket.bind(InternetAddress.anyIPv4, discoveryPort,
          reuseAddress: true, reusePort: !Platform.isWindows && !Platform.isAndroid);
    } on SocketException catch (e) {
      throw TransportException('Не удалось открыть порт поиска в сети: ${e.message}');
    }
    _udp!.broadcastEnabled = true;
    _udp!.listen((ev) {
      if (ev == RawSocketEvent.read) {
        final d = _udp?.receive();
        if (d != null) _onBeacon(d);
      }
    });
    _beaconTimer = Timer.periodic(_beaconEvery, (_) => _beacon());
    _beacon();
    _events.add(TransportState(true, null));
  }

  @override
  Future<void> stop() async {
    _beaconTimer?.cancel();
    _beaconTimer = null;
    _udp?.close();
    _udp = null;
    await _server?.close();
    _server = null;
    for (final c in _links.values.toList()) {
      c.socket.destroy();
    }
    if (Platform.isAndroid) {
      try {
        await _android.invokeMethod('release');
      } on PlatformException catch (_) {}
    }
  }

  void _beacon() {
    final server = _server;
    final udp = _udp;
    if (server == null || udp == null) return;
    final b = BytesBuilder()
      ..add(_magic.codeUnits)
      ..add(_runId)
      ..add([server.port >> 8, server.port & 0xff]);
    final bytes = b.toBytes();
    for (final target in _broadcastTargets()) {
      try {
        udp.send(bytes, target, discoveryPort);
      } on SocketException catch (_) {
        // Some interfaces refuse broadcast; the others still work.
      }
    }
  }

  /// 255.255.255.255 does not leave every interface on every OS, so also
  /// send to each /24 network's broadcast address we are on.
  Iterable<InternetAddress> _broadcastTargets() sync* {
    yield InternetAddress('255.255.255.255');
    for (final a in _localAddresses) {
      final p = a.rawAddress;
      yield InternetAddress('${p[0]}.${p[1]}.${p[2]}.255');
    }
  }

  List<InternetAddress> _localAddresses = [];

  /// True if a VPN seems to be on. VPNs often hide the local network, so the
  /// app can suggest enabling "allow LAN" in the VPN settings.
  static Future<bool> vpnActive() async {
    try {
      final ifs = await NetworkInterface.list(includeLinkLocal: true);
      final vpn = RegExp(r'^(tun|tap|utun|ppp|ipsec|wg|nordlynx|proton)', caseSensitive: false);
      return ifs.any((i) =>
          vpn.hasMatch(i.name) || i.name.toLowerCase().contains('vpn') || i.name.contains('WireGuard'));
    } on SocketException {
      return false;
    }
  }
  DateTime _addressesAt = DateTime.fromMillisecondsSinceEpoch(0);

  Future<void> _refreshAddresses() async {
    if (DateTime.now().difference(_addressesAt) < const Duration(seconds: 30)) return;
    _addressesAt = DateTime.now();
    try {
      final ifs = await NetworkInterface.list(type: InternetAddressType.IPv4);
      _localAddresses = [
        for (final i in ifs)
          for (final a in i.addresses)
            if (!a.isLoopback && !a.isLinkLocal) a,
      ];
    } on SocketException catch (_) {}
  }

  void _onBeacon(Datagram d) {
    _refreshAddresses();
    final data = d.data;
    if (data.length != _magic.length + 10) return;
    if (String.fromCharCodes(data.sublist(0, _magic.length)) != _magic) return;
    final theirId = data.sublist(_magic.length, _magic.length + 8);
    final port = (data[data.length - 2] << 8) | data[data.length - 1];
    final key = _hex(theirId);
    if (key == _hex(_runId) || _peers.contains(key)) return;
    // The smaller run id connects; the other side waits, unless it has
    // heard several beacons and still nobody came.
    final heard = _heard[key] = (_heard[key] ?? 0) + 1;
    if (_compare(_runId, theirId) > 0 && heard < 4) return;
    _heard.remove(key);
    _peers.add(key);
    Socket.connect(d.address, port, timeout: const Duration(seconds: 5)).then(
      (s) => _accept(s, initiator: true, peerKey: key),
      onError: (Object _) => _peers.remove(key),
    );
  }

  void _accept(Socket socket, {required bool initiator, required String? peerKey}) {
    socket.setOption(SocketOption.tcpNoDelay, true);
    final link = _nextLink++;
    final conn = _Conn(socket, peerKey, initiator);
    _links[link] = conn;
    socket.add(_runId);
    socket.listen(
      (chunk) {
        conn.buffer.add(chunk);
        _drain(link, conn);
      },
      onDone: () => _closed(link),
      onError: (Object _) => _closed(link),
      cancelOnError: true,
    );
    // A connection that never says hello is dropped.
    Timer(const Duration(seconds: 10), () {
      if (_links[link] == conn && !conn.up) _closed(link);
    });
  }

  /// Handles the 8-byte hello. Returns false if the link was closed.
  bool _hello(int link, _Conn c, Uint8List id) {
    final key = _hex(id);
    if (key == _hex(_runId)) {
      _closed(link);
      return false;
    }
    // Both sides connected at once: keep the connection opened by the
    // smaller run id. Both ends apply the same rule, so they agree.
    final iAmSmaller = _compare(_runId, id) < 0;
    final keepInitiatedByMe = iAmSmaller;
    for (final e in _links.entries.toList()) {
      if (e.key == link || !e.value.up || e.value.peerKey != key) continue;
      if (c.initiator == keepInitiatedByMe) {
        _closed(e.key);
      } else {
        _closed(link);
        return false;
      }
    }
    c.peerKey = key;
    c.up = true;
    _peers.add(key);
    _heard.remove(key);
    _events.add(LinkUp(link, mtu, c.initiator));
    return true;
  }

  void _drain(int link, _Conn c) {
    final bytes = c.buffer.takeBytes();
    var off = 0;
    if (!c.up) {
      if (bytes.length < 8) {
        c.buffer.add(bytes);
        return;
      }
      if (!_hello(link, c, Uint8List.sublistView(bytes, 0, 8))) return;
      off = 8;
    }
    while (bytes.length - off >= 4) {
      final len = ByteData.sublistView(bytes, off, off + 4).getUint32(0);
      if (len == 0 || len > _maxFrame) {
        c.socket.destroy();
        return;
      }
      if (bytes.length - off - 4 < len) break;
      _events.add(LinkData(link, Uint8List.sublistView(bytes, off + 4, off + 4 + len)));
      off += 4 + len;
    }
    if (off < bytes.length) c.buffer.add(Uint8List.sublistView(bytes, off));
  }

  void _closed(int link) {
    final c = _links.remove(link);
    if (c == null) return;
    final key = c.peerKey;
    if (key != null && !_links.values.any((o) => o.peerKey == key)) _peers.remove(key);
    c.socket.destroy();
    if (c.up) _events.add(LinkDown(link));
  }

  @override
  void send(int link, Uint8List data) {
    final c = _links[link];
    if (c == null || !c.up) return;
    final header = ByteData(4)..setUint32(0, data.length);
    c.socket.add(header.buffer.asUint8List());
    c.socket.add(data);
  }

  @override
  void disconnect(int link) => _closed(link);

  static String _hex(List<int> b) => b.map((x) => x.toRadixString(16).padLeft(2, '0')).join();

  static int _compare(List<int> a, List<int> b) {
    for (var i = 0; i < a.length; i++) {
      if (a[i] != b[i]) return a[i] - b[i];
    }
    return 0;
  }
}

class _Conn {
  _Conn(this.socket, this.peerKey, this.initiator);
  final Socket socket;
  String? peerKey;
  final bool initiator;
  bool up = false;
  final buffer = BytesBuilder(copy: false);
}
