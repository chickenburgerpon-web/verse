import 'dart:async';
import 'dart:typed_data';

import 'package:verse_app/src/transport.dart';

/// Two in-memory transports wired to each other, like two phones in range.
class FakeTransport implements Transport {
  FakeTransport._(this.initiator);

  static (FakeTransport, FakeTransport) pair() {
    final a = FakeTransport._(true);
    final b = FakeTransport._(false);
    a._other = b;
    b._other = a;
    return (a, b);
  }

  final bool initiator;
  late FakeTransport _other;
  final _events = StreamController<LinkEvent>.broadcast(sync: true);
  bool _started = false;
  static const link = 7;

  @override
  String get name => 'Тест';

  @override
  Stream<LinkEvent> get events => _events.stream;

  @override
  Future<void> start() async {
    _started = true;
    if (_other._started) {
      // Responder first, then initiator, like a real connection.
      final (resp, init) = initiator ? (_other, this) : (this, _other);
      resp._events.add(LinkUp(link, 180, false));
      init._events.add(LinkUp(link, 180, true));
    }
  }

  @override
  Future<void> stop() async {}

  @override
  void send(int l, Uint8List data) {
    // Deliver asynchronously, as a radio would.
    scheduleMicrotask(() => _other._events.add(LinkData(link, data)));
  }

  @override
  void disconnect(int l) {}

  /// Pretend the other phone is [dbm] strong (Bluetooth proximity).
  void rssi(int dbm) => _events.add(LinkRssi(link, dbm));
}
