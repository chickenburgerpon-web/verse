import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/lan.dart';
import 'package:verse_app/src/transport.dart';

/// Two LAN transports on this machine find each other by broadcast and
/// exchange framed data over TCP.
void main() {
  test('discovery, single link and framing', () async {
    final a = Lan();
    final b = Lan();
    final upA = Completer<LinkUp>();
    final upB = Completer<LinkUp>();
    final gotB = Completer<Uint8List>();
    final linksA = <int>[];
    a.events.listen((e) {
      if (e is LinkUp) {
        linksA.add(e.link);
        if (!upA.isCompleted) upA.complete(e);
      }
    });
    b.events.listen((e) {
      if (e is LinkUp && !upB.isCompleted) upB.complete(e);
      if (e is LinkData && !gotB.isCompleted) gotB.complete(e.data);
    });
    await a.start();
    await b.start();
    final la = await upA.future.timeout(const Duration(seconds: 20));
    final lb = await upB.future.timeout(const Duration(seconds: 20));
    expect(la.initiator != lb.initiator, isTrue);
    final payload = Uint8List.fromList(List.generate(40000, (i) => i % 251));
    a.send(la.link, payload);
    expect(await gotB.future.timeout(const Duration(seconds: 5)), payload);
    // Let a few more beacons pass: still exactly one link.
    await Future<void>.delayed(const Duration(seconds: 13));
    expect(linksA.length, 1);
    await a.stop();
    await b.stop();
  }, timeout: const Timeout(Duration(seconds: 60)));
}
