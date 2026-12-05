import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:verse_app/screens/channel.dart';
import 'package:verse_app/screens/group_chat.dart';
import 'package:verse_app/screens/home.dart';
import 'package:verse_app/screens/new_group.dart';
import 'package:verse_app/screens/profile.dart';
import 'package:verse_app/src/core.dart';
import 'package:verse_app/src/verse_ffi.dart';
import 'package:verse_app/theme.dart';

/// The new screens open and show what the core has, without layout errors.
void main() {
  testWidgets('home, profile, group and channel screens render', (tester) async {
    final dir = Directory.systemTemp.createTempSync('verse_ui');
    final a = VerseCore.withTransports(VerseFfi.open('${dir.path}/a.db', '55' * 32), []);
    final b = VerseCore.withTransports(VerseFfi.open('${dir.path}/b.db', '66' * 32), []);
    a.setProfile(name: 'Миша', about: 'Создатель Verse', avatar: null);
    b.setName('Оля');
    a.addContact(b.me().card);
    final g = a.createGroup('Друзья', [b.me().id]);
    a.sendGroupText(g.id, 'всем привет');

    Future<void> show(Widget w) async {
      await tester.pumpWidget(MaterialApp(theme: VerseTheme.dark(), home: w));
      await tester.pump(const Duration(milliseconds: 100));
    }

    await show(HomeScreen(core: a));
    expect(find.text('Verse · Обновления'), findsOneWidget);
    expect(find.text('Друзья'), findsOneWidget);
    expect(find.text('Оля'), findsOneWidget);

    await show(ProfileScreen(core: a));
    expect(find.text('Создатель Verse'), findsOneWidget);

    await show(GroupChatScreen(core: a, groupId: g.id));
    expect(find.text('всем привет'), findsOneWidget);

    await show(NewGroupScreen(core: a));
    expect(find.text('Оля'), findsOneWidget);

    await show(ChannelScreen(core: a));
    expect(find.textContaining('Здесь появятся'), findsOneWidget);

    await tester.pumpWidget(const SizedBox());
    a.dispose();
    b.dispose();
    dir.deleteSync(recursive: true);
  });
}
