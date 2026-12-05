import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as img;
import 'package:material_ui/material_ui.dart';
import 'package:verse_app/screens/chat.dart';
import 'package:verse_app/screens/common.dart';
import 'package:verse_app/src/attach.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/models.dart';
import 'package:verse_app/src/verse_ffi.dart';
import 'package:verse_app/theme.dart';

ChatMessage _msg(Map<String, dynamic> file, {bool outgoing = false}) => ChatMessage.fromJson({
  'id': 1,
  'peer': 'aa',
  'outgoing': outgoing,
  'text': '',
  'at': 0,
  'status': outgoing ? 'sent' : 'received',
  'file': file,
});

void main() {
  test('file messages parse and preview', () {
    final m = _msg({
      'id': '00',
      'name': 'cat.jpg',
      'mime': 'image/jpeg',
      'size': 1500000,
      'path': '/x/cat.jpg',
      'thumb': null,
      'done': 3,
      'total': 10,
      'state': 'transferring',
    });
    expect(m.file!.isImage, isTrue);
    expect(m.file!.progress, closeTo(0.3, 1e-9));
    expect(m.preview, '📷 Фото');
    expect(mimeOf('Clip.MOV'), 'video/quicktime');
    expect(mimeOf('noext'), 'application/octet-stream');
    expect(humanSize(1536 * 1024), '1,5 МБ');
  });

  test('thumbnails fit in one message', () {
    final big = img.Image(width: 3000, height: 2000);
    for (final p in big) {
      p
        ..r = p.x % 256
        ..g = p.y % 256
        ..b = (p.x * p.y) % 256;
    }
    final t = shrinkThumb(img.encodeJpg(big, quality: 90))!;
    expect(t.length, lessThanOrEqualTo(maxThumbBytes));
    expect(img.decodeJpg(t)!.width, lessThanOrEqualTo(320));
  });

  testWidgets('file bubbles render while moving and when done', (tester) async {
    for (final file in [
      {
        'id': '01',
        'name': 'отчёт.pdf',
        'mime': 'application/pdf',
        'size': 40000,
        'path': '/nowhere/отчёт.pdf',
        'done': 1,
        'total': 3,
        'state': 'transferring',
      },
      {
        'id': '02',
        'name': 'video.mp4',
        'mime': 'video/mp4',
        'size': 4000000,
        'path': '/nowhere/video.mp4',
        'thumb': null,
        'done': 250,
        'total': 250,
        'state': 'complete',
      },
      {
        'id': '03',
        'name': 'cat.jpg',
        'mime': 'image/jpeg',
        'size': 90000,
        'path': '/nowhere/cat.jpg',
        'thumb': null,
        'done': 0,
        'total': 6,
        'state': 'failed',
      },
    ]) {
      final m = _msg(file);
      if (file['id'] == '03') m.file!.state = FileState.failed;
      await tester.pumpWidget(
        MaterialApp(
          theme: VerseTheme.dark(),
          home: Scaffold(body: MessageBubble(m)),
        ),
      );
      await tester.pump();
      expect(tester.takeException(), isNull);
    }
  });

  testWidgets('a sent photo shows in the chat with its thumbnail', (tester) async {
    final dir = Directory.systemTemp.createTempSync('verse_files');
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '77' * 32), []);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '88' * 32), []);
    a.setName('Аня');
    b.setName('Боря');
    final c = a.addContact(b.me().card);
    final src = File('${dir.path}/tmp-photo')
      ..writeAsBytesSync(img.encodeJpg(img.Image(width: 64, height: 48)));
    final thumb = shrinkThumb(src.readAsBytesSync());
    final id = a.sendFile(
      peer: c.id,
      path: src.path,
      name: 'фото.jpg',
      mime: 'image/jpeg',
      thumb: thumb,
    );
    expect(src.existsSync(), isFalse, reason: 'the core moved it into its folder');
    final m = a.history(c.id).firstWhere((m) => m.id == id);
    expect(m.file!.name, 'фото.jpg');
    expect(File(m.file!.path).existsSync(), isTrue);
    expect(m.file!.thumb, isNotNull);

    await tester.pumpWidget(
      MaterialApp(
        theme: VerseTheme.dark(),
        home: ChatScreen(core: a, contact: c),
      ),
    );
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.byTooltip('Прикрепить фото, видео или файл'), findsOneWidget);
    expect(tester.takeException(), isNull);
    a.dispose();
    b.dispose();
  });
}
