import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/touch.dart';
import 'package:verse_app/src/verse_ffi.dart';

import 'fake_transport.dart';

/// Two phones held back to back see each other's card and swap contacts.
void main() {
  test('touch: both see the card, both say yes, both are contacts', () async {
    final dir = Directory.systemTemp.createTempSync('verse_touch');
    final (ta, tb) = FakeTransport.pair();
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '55' * 32), [ta]);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '66' * 32), [tb]);
    a.setProfile(name: 'Миша', about: 'Создатель', avatar: null);
    b.setName('Оля');
    await b.startTransports();
    await a.startTransports();
    await Future<void>.delayed(const Duration(milliseconds: 200));

    final ca = TouchController(a);
    final cb = TouchController(b);

    // Far apart: nothing happens.
    for (var i = 0; i < 4; i++) {
      ta.rssi(-70);
      tb.rssi(-70);
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
    expect(ca.phase, TouchPhase.idle);
    expect(cb.phase, TouchPhase.idle);

    // One lucky reading is not enough.
    ta.rssi(-30);
    expect(ca.phase, TouchPhase.idle);

    // Back to back.
    for (var i = 0; i < 3; i++) {
      ta.rssi(-30);
      tb.rssi(-32);
    }
    await Future<void>.delayed(const Duration(milliseconds: 300));
    expect(ca.phase, TouchPhase.offer);
    expect(cb.phase, TouchPhase.offer);
    expect(ca.card!.name, 'Оля');
    expect(cb.card!.name, 'Миша');
    expect(cb.card!.about, 'Создатель');

    ca.accept();
    expect(ca.phase, TouchPhase.waiting);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(cb.card!.accept, isTrue);
    cb.accept();
    expect(cb.phase, TouchPhase.done);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(ca.phase, TouchPhase.done);

    expect(a.contacts().single.name, 'Оля');
    final mb = b.contacts().single;
    expect(mb.name, 'Миша');
    expect(mb.about, 'Создатель');
    expect(mb.request, isFalse);

    // And they can talk.
    final got = b.messages.first;
    a.sendText(b.me().id, 'привет');
    expect((await got.timeout(const Duration(seconds: 5))).text, 'привет');

    ca.dispose();
    cb.dispose();
    a.dispose();
    b.dispose();
    dir.deleteSync(recursive: true);
  });

  test('touch: a card from a phone that is not close is not shown', () async {
    final dir = Directory.systemTemp.createTempSync('verse_touch2');
    final (ta, tb) = FakeTransport.pair();
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '77' * 32), [ta]);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '88' * 32), [tb]);
    a.setName('Аня');
    b.setName('Боря');
    await b.startTransports();
    await a.startTransports();
    await Future<void>.delayed(const Duration(milliseconds: 200));
    final cb = TouchController(b);

    // A pushes its card while B measures it across the room.
    tb.rssi(-75);
    a.touchOffer(FakeTransport.link);
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(cb.card, isNull);
    expect(b.contacts(), isEmpty);

    cb.dispose();
    a.dispose();
    b.dispose();
    dir.deleteSync(recursive: true);
  });
}
