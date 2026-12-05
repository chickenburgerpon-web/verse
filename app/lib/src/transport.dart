import 'dart:typed_data';

/// A way to reach neighbours: Bluetooth, the local network, later the
/// internet. Transports only move opaque bytes over "links"; the Rust core
/// does the encryption, fragmentation and retries.
abstract interface class Transport {
  /// Shown to the user, e.g. "Bluetooth" or "Wi‑Fi".
  String get name;

  Stream<LinkEvent> get events;

  Future<void> start();

  Future<void> stop();

  /// Write one fragment to a link. Order per link must be kept.
  void send(int link, Uint8List data);

  void disconnect(int link);
}

sealed class LinkEvent {}

/// A neighbour is connected. [initiator] is true on the side that opened
/// the connection. [mtu] is the largest single write.
class LinkUp extends LinkEvent {
  LinkUp(this.link, this.mtu, this.initiator);
  final int link;
  final int mtu;
  final bool initiator;
}

class LinkMtu extends LinkEvent {
  LinkMtu(this.link, this.mtu);
  final int link;
  final int mtu;
}

/// Signal strength of a link in dBm, while proximity is on (Bluetooth).
class LinkRssi extends LinkEvent {
  LinkRssi(this.link, this.rssi);
  final int link;
  final int rssi;
}

class LinkDown extends LinkEvent {
  LinkDown(this.link);
  final int link;
}

class LinkData extends LinkEvent {
  LinkData(this.link, this.data);
  final int link;
  final Uint8List data;
}

/// The transport switched on or off, or a permission is missing.
class TransportState extends LinkEvent {
  TransportState(this.on, this.reason);
  final bool on;
  final String? reason;
}

class TransportException implements Exception {
  TransportException(this.message);
  final String message;
  @override
  String toString() => message;
}
