import 'package:material_ui/material_ui.dart';
import 'package:mobile_scanner/mobile_scanner.dart';

import '../src/core.dart';

/// Scan a contact's QR code, or paste their code as text.
class AddContactScreen extends StatefulWidget {
  const AddContactScreen({super.key, required this.core});
  final VerseCore core;

  @override
  State<AddContactScreen> createState() => _AddContactScreenState();
}

class _AddContactScreenState extends State<AddContactScreen> {
  bool _done = false;

  void _tryAdd(String text) {
    if (_done || !text.trim().startsWith('VERSE1:')) return;
    try {
      final c = widget.core.addContact(text);
      _done = true;
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text('Добавлен контакт: ${c.name}')));
      Navigator.pop(context);
    } on VerseException catch (e) {
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(content: Text(e.message == 'this is your own card'
            ? 'Это ваш собственный код'
            : 'Код не подходит')),
      );
    }
  }

  Future<void> _paste() async {
    final ctrl = TextEditingController();
    final text = await showDialog<String>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Вставить код'),
        content: TextField(
          controller: ctrl,
          maxLines: 4,
          decoration: const InputDecoration(hintText: 'VERSE1:…'),
        ),
        actions: [
          TextButton(onPressed: () => Navigator.pop(ctx), child: const Text('Отмена')),
          FilledButton(
            onPressed: () => Navigator.pop(ctx, ctrl.text),
            child: const Text('Добавить'),
          ),
        ],
      ),
    );
    if (text != null) _tryAdd(text);
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('Добавить контакт'),
        actions: [
          IconButton(
            tooltip: 'Вставить код текстом',
            icon: const Icon(Icons.content_paste),
            onPressed: _paste,
          ),
        ],
      ),
      body: MobileScanner(
        onDetect: (capture) {
          for (final b in capture.barcodes) {
            final v = b.rawValue;
            if (v != null) _tryAdd(v);
          }
        },
      ),
    );
  }
}
