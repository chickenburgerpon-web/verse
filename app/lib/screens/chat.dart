import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../src/call.dart';
import '../src/core.dart';
import '../src/models.dart';
import 'call.dart';
import 'common.dart';
import 'files.dart';
import 'contact_info.dart';

class ChatScreen extends StatefulWidget {
  const ChatScreen({super.key, required this.core, required this.contact});
  final VerseCore core;
  final Contact contact;

  @override
  State<ChatScreen> createState() => _ChatScreenState();
}

class _ChatScreenState extends State<ChatScreen> {
  final _input = TextEditingController();
  late List<ChatMessage> _messages;
  late final StreamSubscription<ChatMessage> _incoming;
  late final StreamSubscription<(int, MessageStatus)> _statusSub;
  late final StreamSubscription<FileProgress> _fileSub;

  String get _id => widget.contact.id;

  @override
  void initState() {
    super.initState();
    _messages = widget.core.history(_id);
    _incoming = widget.core.messages.listen((m) {
      if (m.group == null && m.peer == _id) setState(() => _messages.add(m));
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
    peer: _id,
    onSent: () {
      if (mounted) setState(() => _messages = widget.core.history(_id));
    },
  );

  /// The contact as the core knows it now (their profile may have changed).
  Contact get _contact {
    for (final c in widget.core.contacts()) {
      if (c.id == _id) return c;
    }
    return widget.contact;
  }

  void _send() {
    final text = _input.text.trim();
    if (text.isEmpty) return;
    try {
      widget.core.sendText(_id, text);
      _input.clear();
      // Re-read so the new message shows with its real id and status.
      setState(() => _messages = widget.core.history(_id));
    } on VerseException catch (e) {
      showError(context, e);
    }
  }

  void _call() {
    final calls = CallManager.instance;
    if (calls == null) return;
    final call = calls.start(widget.contact.id);
    if (call == null) {
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('Сначала завершите текущий звонок')));
      return;
    }
    openCallScreen(call, calls, widget.contact.name);
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: widget.core,
      builder: (context, _) {
        final c = _contact;
        final on = widget.core.nearby.contains(_id);
        return Scaffold(
          appBar: AppBar(
            titleSpacing: 0,
            title: InkWell(
              onTap: () => Navigator.push(
                context,
                MaterialPageRoute(
                  builder: (_) => ContactInfoScreen(core: widget.core, id: _id),
                ),
              ),
              child: Row(
                children: [
                  VerseAvatar(name: c.name, image: c.avatar, radius: 18),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(c.name, overflow: TextOverflow.ellipsis),
                        Text(
                          on ? 'на связи' : 'не на связи, сообщения дождутся встречи',
                          style: Theme.of(context).textTheme.bodySmall,
                          overflow: TextOverflow.ellipsis,
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            actions: [
              IconButton(
                tooltip: 'Позвонить',
                icon: const Icon(Icons.call_outlined),
                onPressed: _call,
              ),
            ],
          ),
          body: Column(
            children: [
              if (c.request) _RequestBanner(core: widget.core, contact: c),
              Expanded(
                child: ListView.builder(
                  reverse: true,
                  padding: const EdgeInsets.all(8),
                  itemCount: _messages.length,
                  itemBuilder: (context, i) => MessageBubble(_messages[_messages.length - 1 - i]),
                ),
              ),
              Composer(
                controller: _input,
                onSend: _send,
                onAttach: _attach,
                hint: on ? 'Сообщение' : 'Сообщение (уйдёт при встрече)',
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

/// Someone who is not in our contacts wrote first.
class _RequestBanner extends StatelessWidget {
  const _RequestBanner({required this.core, required this.contact});
  final VerseCore core;
  final Contact contact;

  @override
  Widget build(BuildContext context) {
    return MaterialBanner(
      leading: const Icon(Icons.person_add_alt),
      content: Text(
        '${contact.name} нет в ваших контактах: этот человек отсканировал ваш код '
        'и написал первым. Добавить в контакты?',
      ),
      actions: [
        TextButton(
          onPressed: () {
            core.removeContact(contact.id);
            Navigator.pop(context);
          },
          child: const Text('Удалить'),
        ),
        TextButton(onPressed: () => core.acceptContact(contact.id), child: const Text('Добавить')),
      ],
    );
  }
}
