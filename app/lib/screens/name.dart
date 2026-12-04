import 'package:material_ui/material_ui.dart';

import '../src/core.dart';
import '../theme.dart';

/// First launch: pick the name contacts will see.
class NameScreen extends StatefulWidget {
  const NameScreen({super.key, required this.core});
  final VerseCore core;

  @override
  State<NameScreen> createState() => _NameScreenState();
}

class _NameScreenState extends State<NameScreen> {
  final _ctrl = TextEditingController();
  String? _error;

  void _save() {
    try {
      widget.core.setName(_ctrl.text);
    } on VerseException {
      setState(() => _error = 'Имя от 1 до 64 символов');
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisAlignment: MainAxisAlignment.center,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const Align(alignment: Alignment.centerLeft, child: Wordmark(height: 56)),
              const SizedBox(height: 8),
              const Text(
                'Сообщения идут напрямую с телефона на телефон. '
                'Без номера, без почты и без сервера.',
              ),
              const SizedBox(height: 32),
              TextField(
                controller: _ctrl,
                autofocus: true,
                maxLength: 64,
                decoration: InputDecoration(
                  labelText: 'Как вас будут видеть контакты',
                  errorText: _error,
                ),
                onSubmitted: (_) => _save(),
              ),
              const SizedBox(height: 16),
              FilledButton(onPressed: _save, child: const Text('Продолжить')),
            ],
          ),
        ),
      ),
    );
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }
}
