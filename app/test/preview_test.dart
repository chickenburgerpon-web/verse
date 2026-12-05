// Renders screenshots for design previews. Not part of the suite:
// run with PREVIEW_OUT=/dir flutter test test/preview_test.dart
import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:verse_app/screens/chat.dart';
import 'package:verse_app/screens/home.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/verse_ffi.dart';
import 'package:verse_app/theme.dart';

import 'fake_transport.dart';

Future<void> loadFont(String family, List<String> files) async {
  final l = FontLoader(family);
  for (final f in files) {
    l.addFont(Future.value(ByteData.sublistView(File(f).readAsBytesSync())));
  }
  await l.load();
}

void main() {
  final out = Platform.environment['PREVIEW_OUT'];
  testWidgets('preview', (tester) async {
    const inter = '/usr/share/fonts/opentype/inter';
    await tester.runAsync(() async {
      await loadFont('Inter', ['$inter/Inter-Regular.otf', '$inter/Inter-Medium.otf', '$inter/Inter-SemiBold.otf', '$inter/Inter-Bold.otf']);
      await loadFont('MaterialIcons', ['/opt/flutter-dl/flutter/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf']);
    });
    final dir = Directory.systemTemp.createTempSync('verse_prev');
    final (ta, tb) = FakeTransport.pair();
    late VerseCore a, b;
    await tester.runAsync(() async {
      a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '11' * 32), [ta]);
      b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '22' * 32), [tb]);
      a.setName('Миша');
      b.setName('Аня');
      a.addContact(b.me().card);
      b.addContact(a.me().card);
      await b.startTransports();
      await a.startTransports();
      await Future<void>.delayed(const Duration(milliseconds: 300));
      a.sendText(b.me().id, 'Привет! Пишу тебе через интернет');
      await Future<void>.delayed(const Duration(milliseconds: 300));
      b.sendText(a.me().id, 'Дошло! Сервера нет, а сообщение пришло');
      await Future<void>.delayed(const Duration(milliseconds: 300));
      a.sendText(b.me().id, 'Шифрование сквозное, видим только мы');
      await Future<void>.delayed(const Duration(milliseconds: 500));
    });
    a.net = const NetState(connected: 14, relays: 1, reachable: true);
    final base = VerseTheme.dark();
    final theme = base.copyWith(textTheme: base.textTheme.apply(fontFamily: 'Inter'));
    final contact = a.contacts().single;

    Future<void> shot(String name, Size size, Widget screen) async {
      final key = GlobalKey();
      tester.view.physicalSize = size * 2;
      tester.view.devicePixelRatio = 2;
      await tester.pumpWidget(RepaintBoundary(
        key: key,
        child: MaterialApp(debugShowCheckedModeBanner: false, theme: theme, home: screen),
      ));
      await tester.pump(const Duration(milliseconds: 500));
      await tester.pump(const Duration(milliseconds: 500));
      final boundary = key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
      await tester.runAsync(() async {
        final img = await boundary.toImage(pixelRatio: 2);
        final png = await img.toByteData(format: ui.ImageByteFormat.png);
        File('$out/$name.png').writeAsBytesSync(png!.buffer.asUint8List());
      });
    }

    await shot('phone_home', const Size(390, 844), HomeScreen(core: a));
    // Again: the first frame comes before the logo image has loaded.
    await shot('phone_home', const Size(390, 844), HomeScreen(core: a));
    await shot('phone_chat', const Size(390, 844), ChatScreen(core: a, contact: contact));
    await shot('pc_home', const Size(1100, 700), HomeScreen(core: a));
    await shot('pc_chat', const Size(1100, 700), ChatScreen(core: a, contact: contact));
    await tester.pumpWidget(const SizedBox());
    await tester.runAsync(() async {
      a.dispose();
      b.dispose();
    });
  }, skip: out == null);
}
