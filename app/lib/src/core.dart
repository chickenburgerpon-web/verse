import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:path_provider/path_provider.dart';

import 'ble.dart';
import 'lan.dart';
import 'models.dart';
import 'transport.dart';
import 'verse_ffi.dart';

/// The app's single connection to the Rust core. It forwards bytes between
/// the core and the Bluetooth module and turns core events into streams and
/// notifications the UI can listen to.
class VerseCore extends ChangeNotifier {
  VerseCore._(this._ffi, this._transports);

  final VerseFfi _ffi;
  final List<Transport> _transports;
  final List<StreamSubscription<LinkEvent>> _subs = [];
  final Map<int, Transport> _linkTransport = {};
  bool _started = false;
  Timer? _ticker;

  final _messages = StreamController<ChatMessage>.broadcast();
  final _statuses = StreamController<(int, MessageStatus)>.broadcast();
  final _posts = StreamController<ChannelPost>.broadcast();
  final _signals = StreamController<(String, String)>.broadcast();
  final _files = StreamController<FileProgress>.broadcast();
  final _touches = StreamController<TouchCard>.broadcast();
  final _rssi = StreamController<(int, String, int)>.broadcast();

  /// Peers connected right now, by link id.
  final Map<int, String> _linkPeers = {};

  /// Set when nobody is nearby for a while and a VPN is on.
  bool vpnHint = false;
  DateTime? _aloneSince;

  /// Internet (libp2p) state; null until it is started.
  NetState? net;
  Timer? _netPoll;
  bool _useInternet = false;
  String _netAddrs = '';

  /// Link ids from here up are internet links (see verse-ffi).
  static const netFirstLink = 1 << 40;

  /// Per transport: null when it works, otherwise what is wrong.
  final Map<String, String?> transportStatus = {};

  /// Incoming messages.
  Stream<ChatMessage> get messages => _messages.stream;

  /// New posts of the update channel.
  Stream<ChannelPost> get channelPosts => _posts.stream;

  /// Status changes of our own messages: (message id, new status).
  Stream<(int, MessageStatus)> get statuses => _statuses.stream;

  /// Files moving: (message id, pieces done, total, state).
  Stream<FileProgress> get files => _files.stream;

  /// Cards shown by phones held right next to ours.
  Stream<TouchCard> get touches => _touches.stream;

  /// Bluetooth signal strength of connected neighbours, while proximity is
  /// on: (link, peer id, dBm).
  Stream<(int, String, int)> get rssi => _rssi.stream;

  /// Live call signals from contacts: (peer id, JSON text).
  Stream<(String, String)> get signals => _signals.stream;

  Set<String> get nearby => _linkPeers.values.toSet();

  /// Contacts reachable over Bluetooth or Wi‑Fi (not the internet).
  Set<String> get nearbyLocal => {
    for (final e in _linkPeers.entries)
      if (e.key < netFirstLink) e.value,
  };

  static const _keyName = 'verse_db_key_v1';

  /// Opens the database, creating its key in the OS keystore on first run.
  static Future<VerseCore> start() async {
    const storage = FlutterSecureStorage();
    var key = await storage.read(key: _keyName);
    if (key == null) {
      final rnd = Random.secure();
      key = List.generate(
        32,
        (_) => rnd.nextInt(256),
      ).map((b) => b.toRadixString(16).padLeft(2, '0')).join();
      await storage.write(key: _keyName, value: key);
    }
    final dir = await getApplicationSupportDirectory();
    final ffi = VerseFfi.open('${dir.path}/verse.db', key);
    final phone = Platform.isAndroid || Platform.isIOS;
    final core = VerseCore._(ffi, [if (phone) Ble(), Lan()]);
    core._useInternet = true;
    core._ticker = Timer.periodic(const Duration(seconds: 5), (_) => core._onTick());
    return core;
  }

  Future<void> _onTick() async {
    _call({'op': 'tick'});
    if (net != null) unawaited(_checkNetAddrs());
    if (_linkPeers.isNotEmpty) {
      _aloneSince = null;
      if (vpnHint) {
        vpnHint = false;
        notifyListeners();
      }
      return;
    }
    _aloneSince ??= DateTime.now();
    if (!vpnHint && DateTime.now().difference(_aloneSince!) > const Duration(seconds: 20)) {
      if (await Lan.vpnActive()) {
        vpnHint = true;
        notifyListeners();
      }
    }
  }

  /// For tests: a core on an already opened database with given transports.
  @visibleForTesting
  static VerseCore withTransports(VerseFfi ffi, List<Transport> transports) {
    final core = VerseCore._(ffi, transports);
    core._ticker = Timer.periodic(const Duration(seconds: 5), (_) => core._call({'op': 'tick'}));
    return core;
  }

  // ---- requests ----------------------------------------------------------

  dynamic _call(Map<String, dynamic> req) {
    final reply = jsonDecode(_ffi.call(jsonEncode(req))) as Map<String, dynamic>;
    for (final o in (reply['outputs'] as List)) {
      final link = o['link'] as int;
      _linkTransport[link]?.send(link, base64Decode(o['data'] as String));
    }
    for (final e in (reply['events'] as List)) {
      _onEvent(e as Map<String, dynamic>);
    }
    final err = reply['error'];
    if (err != null) throw VerseException(err as String);
    return reply['ok'];
  }

  Me me() => Me.fromJson(_call({'op': 'me'}) as Map<String, dynamic>);

  void setName(String name) {
    _call({'op': 'set_name', 'name': name});
    notifyListeners();
  }

  /// Save name, "about me" and picture (a small JPEG, or null).
  void setProfile({required String name, required String about, Uint8List? avatar}) {
    _call({
      'op': 'set_profile',
      'name': name,
      'about': about,
      'avatar': avatar == null ? null : base64Encode(avatar),
    });
    notifyListeners();
  }

  Contact addContact(String card) {
    final c = Contact.fromJson(_call({'op': 'add_contact', 'card': card}) as Map<String, dynamic>);
    notifyListeners();
    return c;
  }

  void removeContact(String id) {
    _call({'op': 'remove_contact', 'peer': id});
    notifyListeners();
  }

  List<Contact> contacts() => (_call({'op': 'contacts'}) as List)
      .map((c) => Contact.fromJson(c as Map<String, dynamic>))
      .toList();

  List<ChatMessage> history(String peer, {int? before, int limit = 100}) =>
      (_call({'op': 'messages', 'peer': peer, 'before': before, 'limit': limit}) as List)
          .map((m) => ChatMessage.fromJson(m as Map<String, dynamic>))
          .toList();

  int sendText(String peer, String text) {
    final id = _call({'op': 'send_text', 'peer': peer, 'text': text}) as int;
    notifyListeners();
    return id;
  }

  /// Send a file to a contact ([peer]) or a group ([group]). [path] must be
  /// a temporary copy: the core moves it into its own folder.
  int sendFile({
    String? peer,
    String? group,
    required String path,
    required String name,
    required String mime,
    Uint8List? thumb,
  }) {
    final id = _call({
      'op': 'send_file',
      'peer': peer,
      'group': group,
      'path': path,
      'name': name,
      'mime': mime,
      'thumb': thumb == null ? null : base64Encode(thumb),
      'take': true,
    }) as int;
    notifyListeners();
    return id;
  }

  void acceptContact(String id) {
    _call({'op': 'accept_contact', 'peer': id});
    notifyListeners();
  }

  // ---- groups ------------------------------------------------------------

  List<Group> groups() => (_call({'op': 'groups'}) as List)
      .map((g) => Group.fromJson(g as Map<String, dynamic>))
      .toList();

  Group? group(String id) {
    for (final g in groups()) {
      if (g.id == id) return g;
    }
    return null;
  }

  Group createGroup(String name, List<String> members) {
    final g = Group.fromJson(
      _call({'op': 'create_group', 'name': name, 'members': members}) as Map<String, dynamic>,
    );
    notifyListeners();
    return g;
  }

  Group addGroupMembers(String group, List<String> members) {
    final g = Group.fromJson(
      _call({'op': 'add_group_members', 'group': group, 'members': members})
          as Map<String, dynamic>,
    );
    notifyListeners();
    return g;
  }

  void leaveGroup(String group) {
    _call({'op': 'leave_group', 'group': group});
    notifyListeners();
  }

  List<ChatMessage> groupHistory(String group, {int? before, int limit = 100}) =>
      (_call({'op': 'group_messages', 'group': group, 'before': before, 'limit': limit}) as List)
          .map((m) => ChatMessage.fromJson(m as Map<String, dynamic>))
          .toList();

  int sendGroupText(String group, String text) {
    final id = _call({'op': 'send_group_text', 'group': group, 'text': text}) as int;
    notifyListeners();
    return id;
  }

  // ---- update channel ------------------------------------------------------

  List<ChannelPost> channelHistory({int? before, int limit = 100}) =>
      (_call({'op': 'channel_posts', 'before': before, 'limit': limit}) as List)
          .map((p) => ChannelPost.fromJson(p as Map<String, dynamic>))
          .toList();

  ChannelPost postToChannel(String text) {
    final p = ChannelPost.fromJson(
      _call({'op': 'post_channel', 'text': text}) as Map<String, dynamic>,
    );
    notifyListeners();
    return p;
  }

  /// Make the channel key on this device; returns its public half.
  String createChannelKey() {
    final k = _call({'op': 'create_channel_key'}) as String;
    notifyListeners();
    return k;
  }

  /// Install the creator's channel key (64 hex digits) on this device.
  void importChannelKey(String key) {
    _call({'op': 'import_channel_key', 'key': key});
    notifyListeners();
  }

  // ---- touch to exchange contacts ------------------------------------------

  /// Measure how close Bluetooth neighbours are (only while the app is open).
  Future<void> setProximity(bool on) async {
    for (final t in _transports) {
      if (t is Ble) await t.setProximity(on);
    }
  }

  /// Show our card to the phone on [link]; [accept] says we agree.
  void touchOffer(int link, {bool accept = false}) {
    _call({'op': 'touch_offer', 'link': link, 'accept': accept});
  }

  /// Exchange contacts with [peer], whose card came by touch.
  Contact touchAccept(String peer) {
    final c = Contact.fromJson(_call({'op': 'touch_accept', 'peer': peer}) as Map<String, dynamic>);
    notifyListeners();
    return c;
  }

  /// Send a call signal now. False when the contact cannot be reached.
  bool sendSignal(String peer, String data) =>
      _call({'op': 'send_signal', 'peer': peer, 'data': data}) as bool;

  // ---- transports ------------------------------------------------------

  /// Starts every transport (again, for those that failed before).
  Future<void> startTransports() async {
    if (!_started) {
      _started = true;
      for (final t in _transports) {
        _subs.add(t.events.listen((e) => _onLink(t, e)));
      }
    }
    if (_useInternet && net == null) unawaited(startInternet());
    for (final t in _transports) {
      if (transportStatus.containsKey(t.name) && transportStatus[t.name] == null) continue;
      try {
        await t.start();
        transportStatus[t.name] = null;
      } catch (e) {
        transportStatus[t.name] = e.toString();
      }
      notifyListeners();
    }
  }

  // ---- internet ----------------------------------------------------------

  /// Addresses to listen on. Phones cannot watch network interfaces from
  /// Rust, so we pass concrete addresses; desktops listen everywhere.
  static Future<List<String>> _listenAddrs() async {
    if (!(Platform.isAndroid || Platform.isIOS)) return [];
    final out = <String>[];
    try {
      for (final i in await NetworkInterface.list()) {
        for (final a in i.addresses) {
          if (a.isLoopback || a.isLinkLocal) continue;
          final proto = a.type == InternetAddressType.IPv6 ? 'ip6' : 'ip4';
          out.add('/$proto/${a.address}/tcp/0');
          out.add('/$proto/${a.address}/udp/0/quic-v1');
        }
      }
    } on SocketException {
      // No network right now; relays still work once it is back.
    }
    return out;
  }

  /// DNS servers of the active network. Only Android can tell us; elsewhere
  /// the core reads the system settings itself.
  static Future<List<String>> _dnsServers() async {
    if (!Platform.isAndroid) return [];
    try {
      final list = await const MethodChannel('verse/lan').invokeListMethod<String>('dnsServers');
      return list ?? [];
    } on PlatformException {
      return [];
    } on MissingPluginException {
      return [];
    }
  }

  /// Diagnostics of the internet connection, for the info sheet.
  Map<String, dynamic> netInfo() => _call({'op': 'net_info'}) as Map<String, dynamic>;

  /// Join the internet: find contacts through the DHT, no server needed.
  Future<void> startInternet() async {
    final addrs = await _listenAddrs();
    final dns = await _dnsServers();
    _netAddrs = addrs.join(',');
    try {
      _call({'op': 'net_start', 'listen': addrs, 'dns': dns});
      net = const NetState();
      transportStatus.remove('Интернет');
      _netPoll ??= Timer.periodic(const Duration(milliseconds: 300), (_) => _call({'op': 'poll'}));
    } on VerseException catch (e) {
      transportStatus['Интернет'] = e.message;
    }
    notifyListeners();
  }

  /// The phone moved to another network: listen on the new addresses.
  Future<void> _checkNetAddrs() async {
    final addrs = (await _listenAddrs()).join(',');
    if (addrs == _netAddrs) return;
    _call({'op': 'net_stop'});
    net = null;
    await startInternet();
  }

  void _onLink(Transport t, LinkEvent e) {
    try {
      switch (e) {
        case LinkUp(:final link, :final mtu, :final initiator):
          _linkTransport[link] = t;
          _call({'op': 'link_up', 'link': link, 'mtu': mtu, 'initiator': initiator});
        case LinkRssi(:final link, :final rssi):
          final peer = _linkPeers[link];
          if (peer != null) _rssi.add((link, peer, rssi));
        case LinkMtu(:final link, :final mtu):
          _call({'op': 'link_mtu', 'link': link, 'mtu': mtu});
        case LinkDown(:final link):
          _call({'op': 'link_down', 'link': link});
          _linkTransport.remove(link);
        case LinkData(:final link, :final data):
          _call({'op': 'link_data', 'link': link, 'data': base64Encode(data)});
        case TransportState(:final on, :final reason):
          transportStatus[t.name] = on ? null : (reason ?? 'выключено');
          notifyListeners();
      }
    } on VerseException catch (err) {
      // A broken or hostile neighbour: drop that link, keep the others.
      debugPrint('link error: ${err.message}');
      if (e case LinkData(:final link)) t.disconnect(link);
    }
  }

  void _onEvent(Map<String, dynamic> e) {
    switch (e['type']) {
      case 'peer_connected':
        _linkPeers[e['link'] as int] = e['peer'] as String;
        notifyListeners();
      case 'peer_disconnected':
        _linkPeers.remove(e['link'] as int);
        notifyListeners();
      case 'message':
        _messages.add(ChatMessage.fromJson(e['message'] as Map<String, dynamic>));
        notifyListeners();
      case 'signal':
        _signals.add((e['peer'] as String, e['data'] as String));
      case 'status':
        _statuses.add((e['id'] as int, MessageStatus.parse(e['status'] as String)));
      case 'file':
        _files.add((
          e['message'] as int,
          e['done'] as int,
          e['total'] as int,
          FileState.parse(e['state'] as String),
        ));
      case 'touch':
        _touches.add(TouchCard.fromJson(e));
      case 'contact' || 'group':
        notifyListeners();
      case 'channel_post':
        _posts.add(ChannelPost.fromJson(e['post'] as Map<String, dynamic>));
        notifyListeners();
      case 'net':
        net = NetState(
          connected: e['connected'] as int,
          relays: e['relays'] as int,
          reachable: e['reachable'] as bool,
        );
        notifyListeners();
    }
  }

  @override
  void dispose() {
    _ticker?.cancel();
    _netPoll?.cancel();
    for (final s in _subs) {
      s.cancel();
    }
    for (final t in _transports) {
      t.stop();
    }
    _ffi.close();
    super.dispose();
  }
}

class VerseException implements Exception {
  VerseException(this.message);
  final String message;
  @override
  String toString() => message;
}

/// What the internet connection looks like.
class NetState {
  const NetState({this.connected = 0, this.relays = 0, this.reachable = false});

  /// Nodes of the DHT we are connected to.
  final int connected;

  /// Relays that forward connections to us.
  final int relays;

  /// Others can reach us (directly or through a relay).
  final bool reachable;

  bool get online => connected > 0;
}
