import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../src/avatar.dart';
import '../src/core.dart';
import 'common.dart';

/// Edit our own profile. It is saved in the encrypted database, so it stays
/// after the app restarts, and contacts get the new version automatically.
class ProfileScreen extends StatefulWidget {
  const ProfileScreen({super.key, required this.core});
  final VerseCore core;

  @override
  State<ProfileScreen> createState() => _ProfileScreenState();
}

class _ProfileScreenState extends State<ProfileScreen> {
  late final _me = widget.core.me();
  late final _name = TextEditingController(text: _me.name ?? '');
  late final _about = TextEditingController(text: _me.about);
  late Uint8List? _avatar = _me.avatar;
  bool _busy = false;

  Future<void> _pick() async {
    setState(() => _busy = true);
    try {
      final a = await pickAvatar();
      if (a != null) setState(() => _avatar = a);
    } catch (e) {
      if (mounted) showError(context, e);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  void _save() {
    try {
      widget.core.setProfile(name: _name.text, about: _about.text, avatar: _avatar);
      Navigator.pop(context);
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  Future<void> _creatorKey() async {
    final ctrl = TextEditingController();
    final key = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Ключ канала обновлений'),
        content: TextField(
          controller: ctrl,
          decoration: const InputDecoration(hintText: '64 символа'),
          autocorrect: false,
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx), child: const Text('Отмена')),
          TextButton(
            onPressed: () => Navigator.pop(ctx, ctrl.text),
            child: const Text('Сохранить'),
          ),
        ],
      ),
    );
    ctrl.dispose();
    if (key == null || !mounted) return;
    try {
      widget.core.importChannelKey(key);
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Готово: теперь вы можете писать в канал обновлений')),
      );
      setState(() {});
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final owner = widget.core.me().channelOwner;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Профиль'),
        actions: [TextButton(onPressed: _busy ? null : _save, child: const Text('Сохранить'))],
      ),
      body: ListView(
        padding: const EdgeInsets.all(24),
        children: [
          Center(
            child: Stack(
              children: [
                GestureDetector(
                  onTap: _busy ? null : _pick,
                  child: ListenableBuilder(
                    listenable: _name,
                    builder: (context, _) =>
                        VerseAvatar(name: _name.text, image: _avatar, radius: 56),
                  ),
                ),
                Positioned(
                  right: 0,
                  bottom: 0,
                  child: IconButton.filled(
                    tooltip: 'Выбрать фото',
                    icon: const Icon(Icons.photo_camera, size: 20),
                    onPressed: _busy ? null : _pick,
                  ),
                ),
              ],
            ),
          ),
          if (_avatar != null)
            Center(
              child: TextButton(
                onPressed: () => setState(() => _avatar = null),
                child: const Text('Убрать фото'),
              ),
            ),
          const SizedBox(height: 24),
          TextField(
            controller: _name,
            maxLength: 64,
            decoration: const InputDecoration(labelText: 'Имя'),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _about,
            maxLength: 200,
            minLines: 2,
            maxLines: 5,
            decoration: const InputDecoration(labelText: 'О себе'),
          ),
          const SizedBox(height: 8),
          Text(
            'Профиль хранится в зашифрованной базе на этом устройстве и не сбрасывается '
            'при перезапуске. Контакты получат изменения автоматически.',
            style: Theme.of(context).textTheme.bodySmall,
          ),
          const SizedBox(height: 32),
          if (owner)
            const ListTile(
              leading: Icon(Icons.campaign),
              title: Text('Вы создатель канала обновлений'),
            )
          else
            Align(
              alignment: Alignment.centerLeft,
              child: TextButton(
                onPressed: _creatorKey,
                child: const Text('Я создатель Verse: ввести ключ канала'),
              ),
            ),
        ],
      ),
    );
  }

  @override
  void dispose() {
    _name.dispose();
    _about.dispose();
    super.dispose();
  }
}
