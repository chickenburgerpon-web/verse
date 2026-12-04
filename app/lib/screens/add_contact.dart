import 'dart:io';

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

  void _tryAdd(String text, {bool scanned = false}) {
    if (_done) return;
    if (!text.trim().startsWith('VERSE1:')) {
      // The camera sees all sorts of codes; only complain about pasted text.
      if (!scanned) {
        ScaffoldMessenger.of(context)
            .showSnackBar(const SnackBar(content: Text('Это не код Verse')));
      }
      return;
    }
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
      body: Platform.isAndroid || Platform.isIOS
          ? MobileScanner(
              onDetect: (capture) {
                for (final b in capture.barcodes) {
                  final v = b.rawValue;
                  if (v != null) _tryAdd(v, scanned: true);
                }
              },
            )
          : _PasteBox(onAdd: _tryAdd),
    );
  }
}

/// On a computer there is no camera scanner: paste the code instead.
class _PasteBox extends StatefulWidget {
  const _PasteBox({required this.onAdd});
  final void Function(String) onAdd;

  @override
  State<_PasteBox> createState() => _PasteBoxState();
}

class _PasteBoxState extends State<_PasteBox> {
  final _ctrl = TextEditingController();

  @override
  Widget build(BuildContext context) {
    return ListView(
      padding: const EdgeInsets.all(24),
      children: [
        const Text(
          'На телефоне откройте «Мой QR-код» → «Скопировать код текстом», '
          'перешлите текст на компьютер (например, себе в мессенджер) и вставьте сюда.',
        ),
        const SizedBox(height: 16),
        TextField(
          controller: _ctrl,
          maxLines: 5,
          decoration: const InputDecoration(
            hintText: 'VERSE1:…',
            border: OutlineInputBorder(),
          ),
        ),
        const SizedBox(height: 16),
        FilledButton(
          onPressed: () => widget.onAdd(_ctrl.text),
          child: const Text('Добавить'),
        ),
      ],
    );
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }
}
