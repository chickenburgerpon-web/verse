import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/verse_ffi.dart';

import 'fake_transport.dart';

/// Only one side scanned the other's code; the first message brings the
/// writer's contact and profile to the other side right away.
void main() {
  test('a message from someone who has our code shows up as a request', () async {
    final dir = Directory.systemTemp.createTempSync('verse_req');
    final (ta, tb) = FakeTransport.pair();
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '33' * 32), [ta]);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '44' * 32), [tb]);
    a.setProfile(name: 'Миша', about: 'Создатель', avatar: null);
    b.setName('Оля');
    a.addContact(b.me().card);
    await b.startTransports();
    await a.startTransports();
    await Future<void>.delayed(const Duration(milliseconds: 200));

    final got = b.messages.first;
    a.sendText(b.me().id, 'привет!');
    expect((await got.timeout(const Duration(seconds: 5))).text, 'привет!');
    final c = b.contacts().single;
    expect(c.name, 'Миша');
    expect(c.about, 'Создатель');
    expect(c.request, isTrue);
    expect(c.last?.text, 'привет!');

    b.acceptContact(c.id);
    expect(b.contacts().single.request, isFalse);

    final g = a.createGroup('Тест', [b.me().id]);
    await Future<void>.delayed(const Duration(milliseconds: 300));
    expect(b.groups().single.name, 'Тест');
    final gm = a.messages.firstWhere((m) => m.group == g.id);
    b.sendGroupText(g.id, 'в группу');
    expect((await gm.timeout(const Duration(seconds: 5))).text, 'в группу');

    a.dispose();
    b.dispose();
    dir.deleteSync(recursive: true);
  });
}
