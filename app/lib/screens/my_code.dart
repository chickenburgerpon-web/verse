import 'package:material_ui/material_ui.dart';
import 'package:flutter/services.dart';
import 'package:qr_flutter/qr_flutter.dart';

import '../src/core.dart';

/// Shows our contact card as a QR code.
class MyCodeScreen extends StatelessWidget {
  const MyCodeScreen({super.key, required this.core});
  final VerseCore core;

  @override
  Widget build(BuildContext context) {
    final me = core.me();
    return Scaffold(
      appBar: AppBar(title: const Text('Мой QR-код')),
      body: ListView(
        padding: const EdgeInsets.all(24),
        children: [
          Center(
            child: Container(
              color: Colors.white,
              padding: const EdgeInsets.all(12),
              child: QrImageView(data: me.card, size: 280),
            ),
          ),
          const SizedBox(height: 16),
          Text(
            me.name ?? '',
            textAlign: TextAlign.center,
            style: Theme.of(context).textTheme.titleLarge,
          ),
          const SizedBox(height: 16),
          const Text(
            'Пусть собеседник отсканирует этот код в Verse и напишет вам: '
            'его чат сразу появится у вас, сканировать в ответ не обязательно.',
            textAlign: TextAlign.center,
          ),
          const SizedBox(height: 12),
          const Text(
            'Ещё быстрее: откройте Verse на обоих телефонах и приложите их '
            'друг к другу. Вверху появится карточка собеседника.',
            textAlign: TextAlign.center,
            style: TextStyle(color: Colors.white70),
          ),
          const SizedBox(height: 16),
          OutlinedButton.icon(
            icon: const Icon(Icons.copy),
            label: const Text('Скопировать код текстом'),
            onPressed: () {
              Clipboard.setData(ClipboardData(text: me.card));
              ScaffoldMessenger.of(context)
                  .showSnackBar(const SnackBar(content: Text('Скопировано')));
            },
          ),
        ],
      ),
    );
  }
}
