import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'call.dart';

import '../src/call.dart';
import '../src/core.dart';
import '../src/models.dart';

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

  @override
  void initState() {
    super.initState();
    _messages = widget.core.history(widget.contact.id);
    _incoming = widget.core.messages.listen((m) {
      if (m.peer == widget.contact.id) setState(() => _messages.add(m));
    });
    _statusSub = widget.core.statuses.listen((s) {
      final (id, status) = s;
      for (final m in _messages) {
        if (m.id == id) setState(() => m.status = status);
      }
    });
  }

  void _send() {
    final text = _input.text.trim();
    if (text.isEmpty) return;
    try {
      widget.core.sendText(widget.contact.id, text);
      _input.clear();
      // Re-read so the new message shows with its real id and status.
      setState(() => _messages = widget.core.history(widget.contact.id));
    } on VerseException catch (e) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(e.message)));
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

  void _showSafetyNumber() {
    showDialog<void>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Код безопасности'),
        content: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(
              widget.contact.safetyNumber,
              style: const TextStyle(fontFamily: 'monospace', fontSize: 18),
              textAlign: TextAlign.center,
            ),
            const SizedBox(height: 16),
            Text(
              'Сравните эти цифры с экраном ${widget.contact.name}. '
              'Если совпадают, переписку никто не подменяет.',
            ),
          ],
        ),
        actions: [TextButton(onPressed: () => Navigator.pop(ctx), child: const Text('Закрыть'))],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final online = widget.core.nearby.contains(widget.contact.id);
    return Scaffold(
      appBar: AppBar(
        title: ListenableBuilder(
          listenable: widget.core,
          builder: (context, _) {
            final on = widget.core.nearby.contains(widget.contact.id);
            return Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(widget.contact.name),
                Text(
                  on ? 'рядом' : 'не рядом, сообщения дождутся встречи',
                  style: Theme.of(context).textTheme.bodySmall,
                ),
              ],
            );
          },
        ),
        actions: [
          IconButton(tooltip: 'Позвонить', icon: const Icon(Icons.call_outlined), onPressed: _call),
          IconButton(
            tooltip: 'Код безопасности',
            icon: const Icon(Icons.verified_user_outlined),
            onPressed: _showSafetyNumber,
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
              itemBuilder: (context, i) => _Bubble(_messages[_messages.length - 1 - i]),
            ),
          ),
          SafeArea(
            child: Padding(
              padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
              child: Row(
                children: [
                  Expanded(
                    child: TextField(
                      controller: _input,
                      minLines: 1,
                      maxLines: 5,
                      textCapitalization: TextCapitalization.sentences,
                      decoration: InputDecoration(
                        hintText: online ? 'Сообщение' : 'Сообщение (уйдёт при встрече)',
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  IconButton.filled(
                    tooltip: 'Отправить',
                    icon: const Icon(Icons.send),
                    onPressed: _send,
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  @override
  void dispose() {
    _incoming.cancel();
    _statusSub.cancel();
    _input.dispose();
    super.dispose();
  }
}

class _Bubble extends StatelessWidget {
  const _Bubble(this.m);
  final ChatMessage m;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final fg = m.outgoing ? scheme.onPrimaryContainer : scheme.onSurface;
    final time =
        '${m.at.hour.toString().padLeft(2, '0')}:${m.at.minute.toString().padLeft(2, '0')}';
    final icon = switch (m.status) {
      MessageStatus.queued => Icons.schedule,
      MessageStatus.sent => Icons.done,
      MessageStatus.delivered => Icons.done_all,
      MessageStatus.received => null,
    };
    return Align(
      alignment: m.outgoing ? Alignment.centerRight : Alignment.centerLeft,
      child: Container(
        constraints: BoxConstraints(maxWidth: MediaQuery.sizeOf(context).width * 0.8),
        margin: const EdgeInsets.symmetric(vertical: 3),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration: BoxDecoration(
          // Our messages: silver gradient; theirs: plain dark grey.
          gradient: m.outgoing
              ? LinearGradient(
                  begin: Alignment.topLeft,
                  end: Alignment.bottomRight,
                  colors: [scheme.primaryContainer, scheme.secondary],
                )
              : null,
          color: m.outgoing ? null : scheme.surfaceContainerHighest,
          borderRadius: BorderRadius.only(
            topLeft: const Radius.circular(18),
            topRight: const Radius.circular(18),
            bottomLeft: Radius.circular(m.outgoing ? 18 : 4),
            bottomRight: Radius.circular(m.outgoing ? 4 : 18),
          ),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            Text(m.text, style: TextStyle(color: fg, fontSize: 16)),
            const SizedBox(height: 2),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  time,
                  style: Theme.of(context).textTheme.labelSmall
                      ?.copyWith(color: fg.withValues(alpha: 0.6)),
                ),
                if (icon != null) ...[
                  const SizedBox(width: 4),
                  Icon(icon, size: 14, color: fg.withValues(alpha: 0.7)),
                ],
              ],
            ),
          ],
        ),
      ),
    );
  }
}
