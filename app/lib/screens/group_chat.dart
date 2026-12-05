import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
import 'common.dart';
import 'files.dart';
import 'new_group.dart';

class GroupChatScreen extends StatefulWidget {
  const GroupChatScreen({super.key, required this.core, required this.groupId});
  final VerseCore core;
  final String groupId;

  @override
  State<GroupChatScreen> createState() => _GroupChatScreenState();
}

class _GroupChatScreenState extends State<GroupChatScreen> {
  final _input = TextEditingController();
  late List<ChatMessage> _messages;
  late final StreamSubscription<ChatMessage> _incoming;
  late final StreamSubscription<(int, MessageStatus)> _statusSub;
  late final StreamSubscription<FileProgress> _fileSub;

  @override
  void initState() {
    super.initState();
    _messages = widget.core.groupHistory(widget.groupId);
    _incoming = widget.core.messages.listen((m) {
      if (m.group == widget.groupId) setState(() => _messages.add(m));
    });
    _statusSub = widget.core.statuses.listen((s) {
      final (id, status) = s;
      for (final m in _messages) {
        if (m.id == id) setState(() => m.status = status);
      }
    });
    _fileSub = widget.core.files.listen((p) {
      final (id, done, _, state) = p;
      for (final m in _messages) {
        final f = m.file;
        if (m.id == id && f != null) {
          setState(() {
            f.done = done;
            f.state = state;
          });
        }
      }
    });
  }

  void _attach() => attachAndSend(
    context,
    widget.core,
    group: widget.groupId,
    onSent: () {
      if (mounted) setState(() => _messages = widget.core.groupHistory(widget.groupId));
    },
  );

  void _send() {
    final text = _input.text.trim();
    if (text.isEmpty) return;
    try {
      widget.core.sendGroupText(widget.groupId, text);
      _input.clear();
      setState(() => _messages = widget.core.groupHistory(widget.groupId));
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  void _showMembers(Group g) {
    final me = widget.core.me().id;
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: ListView(
          shrinkWrap: true,
          children: [
            ListTile(title: Text('Участники: ${g.members.length}')),
            for (final m in g.members)
              ListTile(
                leading: VerseAvatar(name: m.name),
                title: Text(m.id == me ? '${m.name} (вы)' : m.name),
                subtitle: m.id == g.owner ? const Text('создатель') : null,
              ),
          ],
        ),
      ),
    );
  }

  Future<void> _leave(Group g) async {
    final ok = await showDialog<bool>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: Text('Выйти из «${g.name}»?'),
        content: const Text('Переписка группы удалится с этого устройства.'),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx, false), child: const Text('Отмена')),
          TextButton(onPressed: () => Navigator.pop(ctx, true), child: const Text('Выйти')),
        ],
      ),
    );
    if (ok != true || !mounted) return;
    try {
      widget.core.leaveGroup(g.id);
      Navigator.pop(context);
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.core,
      builder: (context, _) {
        final g = widget.core.group(widget.groupId);
        if (g == null) {
          return Scaffold(
            appBar: AppBar(),
            body: const Center(child: Text('Группы больше нет')),
          );
        }
        return Scaffold(
          appBar: AppBar(
            titleSpacing: 0,
            title: InkWell(
              onTap: () => _showMembers(g),
              child: Row(
                children: [
                  VerseAvatar(name: g.name, icon: Icons.group, radius: 18),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(g.name, overflow: TextOverflow.ellipsis),
                        Text(
                          'участников: ${g.members.length}',
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            actions: [
              PopupMenuButton<String>(
                onSelected: (v) {
                  switch (v) {
                    case 'members':
                      _showMembers(g);
                    case 'add':
                      Navigator.push(
                        context,
                        MaterialPageRoute(
                          builder: (_) => NewGroupScreen(core: widget.core, groupId: g.id),
                        ),
                      );
                    case 'leave':
                      _leave(g);
                  }
                },
                itemBuilder: (_) => [
                  const PopupMenuItem(value: 'members', child: Text('Участники')),
                  if (g.mine) const PopupMenuItem(value: 'add', child: Text('Добавить людей')),
                  const PopupMenuItem(value: 'leave', child: Text('Выйти из группы')),
                ],
              ),
            ],
          ),
          body: Column(
            children: [
              Expanded(
                child: ListView.builder(
                  reverse: true,
                  padding: const EdgeInsets.all(8),
                  itemCount: _messages.length,
                  itemBuilder: (context, i) {
                    final m = _messages[_messages.length - 1 - i];
                    return MessageBubble(m, author: g.nameOf(m.peer));
                  },
                ),
              ),
              Composer(
                controller: _input,
                onSend: _send,
                onAttach: _attach,
                hint: 'Сообщение в группу',
              ),
            ],
          ),
        );
      },
    );
  }

  @override
  void dispose() {
    _incoming.cancel();
    _statusSub.cancel();
    _fileSub.cancel();
    _input.dispose();
    super.dispose();
  }
}
