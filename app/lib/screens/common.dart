import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../src/models.dart';
import 'files.dart';

/// Round picture of a person or group: their photo, or the first letter.
class VerseAvatar extends StatelessWidget {
  const VerseAvatar({super.key, required this.name, this.image, this.radius = 20, this.icon});
  final String name;
  final Uint8List? image;
  final double radius;

  /// Shown instead of the letter when there is no photo.
  final IconData? icon;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final letter = name.trim().isEmpty ? '?' : name.trim().characters.first.toUpperCase();
    return CircleAvatar(
      radius: radius,
      backgroundColor: scheme.surfaceContainerHighest,
      foregroundColor: scheme.onSurface,
      backgroundImage: image == null ? null : MemoryImage(image!),
      child: image != null
          ? null
          : icon != null
          ? Icon(icon, size: radius)
          : Text(
              letter,
              style: TextStyle(fontWeight: FontWeight.w900, fontSize: radius * 0.8),
            ),
    );
  }
}

String hhmm(DateTime t) =>
    '${t.hour.toString().padLeft(2, '0')}:${t.minute.toString().padLeft(2, '0')}';

/// Time for the chat list: hours today, date otherwise.
String shortTime(DateTime t) {
  final now = DateTime.now();
  if (t.year == now.year && t.month == now.month && t.day == now.day) return hhmm(t);
  return '${t.day.toString().padLeft(2, '0')}.${t.month.toString().padLeft(2, '0')}';
}

/// Date and time, like 05.12.2026 13:04.
String fullTime(DateTime t) =>
    '${t.day.toString().padLeft(2, '0')}.${t.month.toString().padLeft(2, '0')}.${t.year} ${hhmm(t)}';

/// One chat bubble. [author] is shown above incoming group messages.
class MessageBubble extends StatelessWidget {
  const MessageBubble(this.m, {super.key, this.author});
  final ChatMessage m;
  final String? author;

  @override
  Widget build(BuildContext context) {
    final scheme = Theme.of(context).colorScheme;
    final fg = m.outgoing ? scheme.onPrimaryContainer : scheme.onSurface;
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
        padding: m.file != null && (m.file!.isImage || m.file!.isVideo)
            ? const EdgeInsets.fromLTRB(4, 4, 8, 6)
            : const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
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
            if (author != null && !m.outgoing)
              Align(
                alignment: Alignment.centerLeft,
                child: Text(
                  author!,
                  style: TextStyle(
                    color: fg.withValues(alpha: 0.7),
                    fontWeight: FontWeight.w700,
                    fontSize: 13,
                  ),
                ),
              ),
            if (m.file != null)
              Padding(
                padding: const EdgeInsets.only(top: 2, bottom: 2),
                child: FileContent(m, fg: fg),
              ),
            if (m.text.isNotEmpty) Text(m.text, style: TextStyle(color: fg, fontSize: 16)),
            const SizedBox(height: 2),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  hhmm(m.at),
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

/// Text field with a send button, at the bottom of a chat.
class Composer extends StatelessWidget {
  const Composer({
    super.key,
    required this.controller,
    required this.onSend,
    required this.hint,
    this.onAttach,
  });
  final TextEditingController controller;
  final VoidCallback onSend;
  final String hint;

  /// Shows a paper-clip button when set.
  final VoidCallback? onAttach;

  @override
  Widget build(BuildContext context) {
    return SafeArea(
      child: Padding(
        padding: const EdgeInsets.fromLTRB(8, 0, 8, 8),
        child: Row(
          children: [
            if (onAttach != null)
              IconButton(
                tooltip: 'Прикрепить фото, видео или файл',
                icon: const Icon(Icons.attach_file),
                onPressed: onAttach,
              ),
            Expanded(
              child: TextField(
                controller: controller,
                minLines: 1,
                maxLines: 5,
                textCapitalization: TextCapitalization.sentences,
                decoration: InputDecoration(hintText: hint),
              ),
            ),
            const SizedBox(width: 8),
            IconButton.filled(
              tooltip: 'Отправить',
              icon: const Icon(Icons.send),
              onPressed: onSend,
            ),
          ],
        ),
      ),
    );
  }
}

/// Core errors come in English; show the common ones in Russian.
String ruError(Object e) {
  final m = '$e';
  const known = {
    'unknown contact':
        'Нет ключа этого человека: отсканируйте его QR-код или дождитесь, '
        'пока он вам напишет.',
    'message is too long': 'Слишком длинное сообщение.',
    'invalid profile': 'Имя от 1 до 64 символов, описание до 512 байт, фото до 10 КБ.',
    'unknown group': 'Такой группы больше нет.',
    'only the group\'s creator can do that': 'Это может только создатель группы.',
    'this is not the key of the update channel': 'Это не ключ канала обновлений.',
    'only the creator can post to the update channel': 'Писать в канал может только создатель.',
    'this is your own card': 'Это ваш собственный код.',
    'cannot read or write the file': 'Не получилось прочитать или записать файл.',
  };
  if (m.startsWith('a group holds at most')) return 'В группе может быть не больше 50 человек.';
  return known[m] ?? m;
}

void showError(BuildContext context, Object e) {
  ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(ruError(e))));
}
