import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/models.dart';
import 'package:verse_app/src/verse_ffi.dart';

import 'fake_transport.dart';

/// Two full app cores (Rust + Dart glue) chatting over a fake link.
void main() {
  test('two cores add each other and chat', () async {
    final dir = Directory.systemTemp.createTempSync('verse_chat');
    final (ta, tb) = FakeTransport.pair();
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '11' * 32), [ta]);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '22' * 32), [tb]);
    a.setName('Аня');
    b.setName('Боря');
    a.addContact(b.me().card);
    b.addContact(a.me().card);
    await b.startTransports();
    await a.startTransports();
    await Future<void>.delayed(const Duration(milliseconds: 200));
    expect(a.nearby, contains(b.me().id));

    final got = b.messages.first;
    final delivered = a.statuses.firstWhere((s) => s.$2 == MessageStatus.delivered);
    a.sendText(b.me().id, 'привет');
    expect((await got.timeout(const Duration(seconds: 5))).text, 'привет');
    await delivered.timeout(const Duration(seconds: 5));
    expect(b.history(a.me().id).single.text, 'привет');

    // Call signals arrive as they are and stay out of the chat.
    final signal = b.signals.first;
    expect(a.sendSignal(b.me().id, '{"t":"offer","id":"1"}'), isTrue);
    expect(await signal.timeout(const Duration(seconds: 5)), (a.me().id, '{"t":"offer","id":"1"}'));
    expect(b.history(a.me().id), hasLength(1));
    a.dispose();
    b.dispose();
    dir.deleteSync(recursive: true);
  });
}
