import 'dart:async';

import 'package:flutter/services.dart';

/// Events from the native Bluetooth module (Kotlin on Android, Swift on iOS).
sealed class BleEvent {}

/// A neighbour connected and subscribed. [initiator] is true when we
/// opened the connection (we are the Bluetooth central).
class BleLinkUp extends BleEvent {
  BleLinkUp(this.link, this.mtu, this.initiator);
  final int link;
  final int mtu;
  final bool initiator;
}

class BleLinkMtu extends BleEvent {
  BleLinkMtu(this.link, this.mtu);
  final int link;
  final int mtu;
}

class BleLinkDown extends BleEvent {
  BleLinkDown(this.link);
  final int link;
}

class BleData extends BleEvent {
  BleData(this.link, this.data);
  final int link;
  final Uint8List data;
}

/// Bluetooth switched on or off, or a permission is missing.
class BleState extends BleEvent {
  BleState(this.on, this.reason);
  final bool on;
  final String? reason;
}

class BleException implements Exception {
  BleException(this.message);
  final String message;
}

class Ble {
  static const _methods = MethodChannel('verse/ble');
  static const _events = EventChannel('verse/ble/events');

  late final Stream<BleEvent> events =
      _events.receiveBroadcastStream().map((raw) => _parse(raw as Map));

  static BleEvent _parse(Map m) {
    final link = (m['link'] as int?) ?? -1;
    switch (m['type']) {
      case 'up':
        return BleLinkUp(link, m['mtu'] as int, m['initiator'] as bool);
      case 'mtu':
        return BleLinkMtu(link, m['mtu'] as int);
      case 'down':
        return BleLinkDown(link);
      case 'data':
        return BleData(link, m['data'] as Uint8List);
      default:
        return BleState(m['on'] as bool? ?? false, m['reason'] as String?);
    }
  }

  /// Asks for permissions if needed, then advertises and scans.
  Future<void> start() async {
    try {
      await _methods.invokeMethod('start');
    } on PlatformException catch (e) {
      throw BleException(e.message ?? e.code);
    }
  }

  Future<void> stop() => _methods.invokeMethod('stop');

  /// Writes one fragment. The native side keeps the order per link.
  void send(int link, Uint8List data) {
    _methods.invokeMethod('send', {'link': link, 'data': data});
  }

  void disconnect(int link) {
    _methods.invokeMethod('disconnect', {'link': link});
  }
}
