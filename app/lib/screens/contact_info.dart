import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../src/models.dart';
import 'common.dart';

/// Someone's profile: photo, name, "about me" and the safety number.
class ContactInfoScreen extends StatelessWidget {
  const ContactInfoScreen({super.key, required this.core, required this.id});
  final VerseCore core;
  final String id;

  @override
  Widget build(BuildContext context) {
    Contact? c;
    for (final x in core.contacts()) {
      if (x.id == id) c = x;
    }
    if (c == null) {
      return Scaffold(
        appBar: AppBar(),
        body: const Center(child: Text('Контакт удалён')),
      );
    }
    final contact = c;
    return Scaffold(
      appBar: AppBar(title: const Text('Профиль')),
      body: ListView(
        padding: const EdgeInsets.all(24),
        children: [
          Center(
            child: VerseAvatar(name: contact.name, image: contact.avatar, radius: 56),
          ),
          const SizedBox(height: 16),
          Text(
            contact.name,
            textAlign: TextAlign.center,
            style: Theme.of(context).textTheme.headlineSmall?.copyWith(fontWeight: FontWeight.w800),
          ),
          if (contact.about.isNotEmpty) ...[
            const SizedBox(height: 8),
            Text(contact.about, textAlign: TextAlign.center),
          ],
          const SizedBox(height: 32),
          Text('Код безопасности', style: Theme.of(context).textTheme.titleSmall),
          const SizedBox(height: 8),
          Text(contact.safetyNumber, style: const TextStyle(fontFamily: 'monospace', fontSize: 16)),
          const SizedBox(height: 8),
          Text(
            'Сравните эти цифры с экраном собеседника. '
            'Если совпадают, переписку никто не подменяет.',
            style: Theme.of(context).textTheme.bodySmall,
          ),
          const SizedBox(height: 32),
          OutlinedButton.icon(
            icon: const Icon(Icons.delete_outline),
            label: const Text('Удалить контакт и переписку'),
            onPressed: () async {
              final ok = await showDialog<bool>(
                context: context,
                builder: (ctx) => AlertDialog(
                  title: Text('Удалить ${contact.name}?'),
                  content: const Text('Переписка с этим человеком удалится с этого устройства.'),
                  actions: [
                    TextButton(
                      onPressed: () => Navigator.pop(ctx, false),
                      child: const Text('Отмена'),
                    ),
                    TextButton(
                      onPressed: () => Navigator.pop(ctx, true),
                      child: const Text('Удалить'),
                    ),
                  ],
                ),
              );
              if (ok == true && context.mounted) {
                core.removeContact(contact.id);
                Navigator.of(context).popUntil((r) => r.isFirst);
              }
            },
          ),
        ],
      ),
    );
  }
}
