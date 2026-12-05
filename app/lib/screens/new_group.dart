import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import 'common.dart';
import 'group_chat.dart';

/// Pick contacts for a new group, or more people for an existing one.
class NewGroupScreen extends StatefulWidget {
  const NewGroupScreen({super.key, required this.core, this.groupId});
  final VerseCore core;

  /// Set when adding people to this group.
  final String? groupId;

  @override
  State<NewGroupScreen> createState() => _NewGroupScreenState();
}

class _NewGroupScreenState extends State<NewGroupScreen> {
  final _name = TextEditingController();
  final _picked = <String>{};

  bool get _adding => widget.groupId != null;

  void _done() {
    try {
      if (_adding) {
        widget.core.addGroupMembers(widget.groupId!, _picked.toList());
        Navigator.pop(context);
      } else {
        if (_name.text.trim().isEmpty) {
          showError(context, 'Введите название группы');
          return;
        }
        final g = widget.core.createGroup(_name.text, _picked.toList());
        Navigator.pushReplacement(
          context,
          MaterialPageRoute(
            builder: (_) => GroupChatScreen(core: widget.core, groupId: g.id),
          ),
        );
      }
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) {
    final already = _adding
        ? {for (final m in widget.core.group(widget.groupId!)?.members ?? []) m.id}
        : <String>{};
    final contacts = widget.core.contacts().where((c) => !already.contains(c.id)).toList();
    return Scaffold(
      appBar: AppBar(
        title: Text(_adding ? 'Добавить в группу' : 'Новая группа'),
        actions: [
          TextButton(
            onPressed: _picked.isEmpty ? null : _done,
            child: Text(_adding ? 'Добавить' : 'Создать'),
          ),
        ],
      ),
      body: Column(
        children: [
          if (!_adding)
            Padding(
              padding: const EdgeInsets.all(16),
              child: TextField(
                controller: _name,
                maxLength: 64,
                autofocus: true,
                decoration: const InputDecoration(labelText: 'Название группы'),
              ),
            ),
          Expanded(
            child: contacts.isEmpty
                ? const Center(child: Text('Некого добавить: сначала добавьте контакты.'))
                : ListView(
                    children: [
                      for (final c in contacts)
                        CheckboxListTile(
                          value: _picked.contains(c.id),
                          onChanged: (v) =>
                              setState(() => v == true ? _picked.add(c.id) : _picked.remove(c.id)),
                          secondary: VerseAvatar(name: c.name, image: c.avatar),
                          title: Text(c.name),
                        ),
                    ],
                  ),
          ),
        ],
      ),
    );
  }

  @override
  void dispose() {
    _name.dispose();
    super.dispose();
  }
}
