import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter_secure_storage/flutter_secure_storage.dart';
import 'package:path_provider/path_provider.dart';

import 'ble.dart';
import 'models.dart';
import 'verse_ffi.dart';

/// The app's single connection to the Rust core. It forwards bytes between
/// the core and the Bluetooth module and turns core events into streams and
/// notifications the UI can listen to.
class VerseCore extends ChangeNotifier {
  VerseCore._(this._ffi, this._ble);

  final VerseFfi _ffi;
  final Ble _ble;
  StreamSubscription<BleEvent>? _bleSub;
  Timer? _ticker;

  final _messages = StreamController<ChatMessage>.broadcast();
  final _statuses = StreamController<(int, MessageStatus)>.broadcast();

  /// Peers connected right now, by link id.
  final Map<int, String> _linkPeers = {};
  String? bleProblem;
  bool bleRunning = false;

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
    final core = VerseCore._(ffi, Ble());
    core._ticker = Timer.periodic(const Duration(seconds: 5), (_) => core._call({'op': 'tick'}));
    return core;
  }

  // ---- requests ----------------------------------------------------------

  dynamic _call(Map<String, dynamic> req) {
    final reply = jsonDecode(_ffi.call(jsonEncode(req))) as Map<String, dynamic>;
    for (final o in (reply['outputs'] as List)) {
      _ble.send(o['link'] as int, base64Decode(o['data'] as String));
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

  // ---- Bluetooth ---------------------------------------------------------

  Future<void> startBluetooth() async {
    _bleSub ??= _ble.events.listen(_onBle);
    try {
      await _ble.start();
      bleRunning = true;
      bleProblem = null;
    } catch (e) {
      bleRunning = false;
      bleProblem = e is BleException ? e.message : e.toString();
    }
    notifyListeners();
  }

  void _onBle(BleEvent e) {
    try {
      switch (e) {
        case BleLinkUp(:final link, :final mtu, :final initiator):
          _call({'op': 'link_up', 'link': link, 'mtu': mtu, 'initiator': initiator});
        case BleLinkMtu(:final link, :final mtu):
          _call({'op': 'link_mtu', 'link': link, 'mtu': mtu});
        case BleLinkDown(:final link):
          _call({'op': 'link_down', 'link': link});
        case BleData(:final link, :final data):
          _call({'op': 'link_data', 'link': link, 'data': base64Encode(data)});
        case BleState(:final on, :final reason):
          bleRunning = on;
          bleProblem = reason;
          notifyListeners();
      }
    } on VerseException catch (err) {
      // A broken or hostile neighbour: drop that link, keep the others.
      debugPrint('link error: ${err.message}');
      if (e case BleData(:final link)) _ble.disconnect(link);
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
    _bleSub?.cancel();
    _ble.stop();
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
