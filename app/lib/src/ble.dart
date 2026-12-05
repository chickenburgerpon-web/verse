import 'dart:async';

import 'package:flutter/services.dart';

import 'transport.dart';

/// Bluetooth LE through the native modules (Kotlin on Android, Swift on iOS).
class Ble implements Transport {
  static const _methods = MethodChannel('verse/ble');
  static const _events = EventChannel('verse/ble/events');

  @override
  String get name => 'Bluetooth';

  @override
  late final Stream<LinkEvent> events =
      _events.receiveBroadcastStream().map((raw) => _parse(raw as Map));

  static LinkEvent _parse(Map m) {
    final link = (m['link'] as int?) ?? -1;
    switch (m['type']) {
      case 'up':
        return LinkUp(link, m['mtu'] as int, m['initiator'] as bool);
      case 'mtu':
        return LinkMtu(link, m['mtu'] as int);
      case 'down':
        return LinkDown(link);
      case 'rssi':
        return LinkRssi(link, m['rssi'] as int);
      case 'data':
        return LinkData(link, m['data'] as Uint8List);
      default:
        return TransportState(m['on'] as bool? ?? false, m['reason'] as String?);
    }
  }

  /// Asks for permissions if needed, then advertises and scans.
  @override
  Future<void> start() async {
    try {
      await _methods.invokeMethod('start');
    } on PlatformException catch (e) {
      throw TransportException(e.message ?? e.code);
    }
  }

  @override
  Future<void> stop() => _methods.invokeMethod('stop');

  /// Writes one fragment. The native side keeps the order per link.
  @override
  void send(int link, Uint8List data) {
    _methods.invokeMethod('send', {'link': link, 'data': data});
  }

  /// Report signal strengths (for touch-to-exchange) or stop doing so.
  Future<void> setProximity(bool on) async {
    try {
      await _methods.invokeMethod('proximity', {'on': on});
    } on PlatformException {
      // Older native side or Bluetooth off: nothing to report.
    }
  }

  @override
  void disconnect(int link) {
    _methods.invokeMethod('disconnect', {'link': link});
  }
}
