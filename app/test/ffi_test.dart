import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/verse_ffi.dart';

/// Checks that the Rust core builds, loads and answers through dart:ffi.
void main() {
  test('open database and read own contact card', () {
    final dir = Directory.systemTemp.createTempSync('verse');
    final ffi = VerseFfi.open('${dir.path}/t.db', '11' * 32);
    final setName = jsonDecode(ffi.call('{"op":"set_name","name":"Тест"}'));
    expect(setName['error'], isNull);
    final me = jsonDecode(ffi.call('{"op":"me"}'));
    expect(me['ok']['name'], 'Тест');
    expect((me['ok']['card'] as String).startsWith('VERSE1:'), isTrue);
    final bad = jsonDecode(ffi.call('{"op":"send_text","peer":"00","text":"x"}'));
    expect(bad['error'], isNotNull);
    ffi.close();
    expect(() => VerseFfi.open('${dir.path}/t.db', '22' * 32), throwsStateError);
    dir.deleteSync(recursive: true);
  });
}
