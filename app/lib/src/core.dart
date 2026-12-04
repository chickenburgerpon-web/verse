import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:flutter/foundation.dart';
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

  /// Peers connected right now, by link id.
  final Map<int, String> _linkPeers = {};

  /// Set when nobody is nearby for a while and a VPN is on.
  bool vpnHint = false;
  DateTime? _aloneSince;

  /// Per transport: null when it works, otherwise what is wrong.
  final Map<String, String?> transportStatus = {};

  /// Incoming messages.
  Stream<ChatMessage> get messages => _messages.stream;

  /// Status changes of our own messages: (message id, new status).
  Stream<(int, MessageStatus)> get statuses => _statuses.stream;

  Set<String> get nearby => _linkPeers.values.toSet();

  static const _keyName = 'verse_db_key_v1';

  /// Opens the database, creating its key in the OS keystore on first run.
  static Future<VerseCore> start() async {
    const storage = FlutterSecureStorage();
    var key = await storage.read(key: _keyName);
    if (key == null) {
      final rnd = Random.secure();
      key = List.generate(32, (_) => rnd.nextInt(256))
          .map((b) => b.toRadixString(16).padLeft(2, '0'))
          .join();
      await storage.write(key: _keyName, value: key);
    }
    final dir = await getApplicationSupportDirectory();
    final ffi = VerseFfi.open('${dir.path}/verse.db', key);
    final phone = Platform.isAndroid || Platform.isIOS;
    final core = VerseCore._(ffi, [if (phone) Ble(), Lan()]);
    core._ticker = Timer.periodic(const Duration(seconds: 5), (_) => core._onTick());
    return core;
  }

  Future<void> _onTick() async {
    _call({'op': 'tick'});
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

  int sendText(String peer, String text) =>
      _call({'op': 'send_text', 'peer': peer, 'text': text}) as int;

  // ---- transports ------------------------------------------------------

  /// Starts every transport (again, for those that failed before).
  Future<void> startTransports() async {
    if (!_started) {
      _started = true;
      for (final t in _transports) {
        _subs.add(t.events.listen((e) => _onLink(t, e)));
      }
    }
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

  void _onLink(Transport t, LinkEvent e) {
    try {
      switch (e) {
        case LinkUp(:final link, :final mtu, :final initiator):
          _linkTransport[link] = t;
          _call({'op': 'link_up', 'link': link, 'mtu': mtu, 'initiator': initiator});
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
      case 'status':
        _statuses.add((e['id'] as int, MessageStatus.parse(e['status'] as String)));
    }
  }

  @override
  void dispose() {
    _ticker?.cancel();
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
