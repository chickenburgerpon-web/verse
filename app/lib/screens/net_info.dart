import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../src/core.dart';

/// What the internet connection is doing, for "why doesn't it connect?".
/// The text can be copied and sent to the developer as is.
Future<void> showNetInfo(BuildContext context, VerseCore core) {
  return showModalBottomSheet<void>(
    context: context,
    isScrollControlled: true,
    showDragHandle: true,
    builder: (context) => _NetInfoSheet(core: core),
  );
}

class _NetInfoSheet extends StatefulWidget {
  const _NetInfoSheet({required this.core});
  final VerseCore core;

  @override
  State<_NetInfoSheet> createState() => _NetInfoSheetState();
}

class _NetInfoSheetState extends State<_NetInfoSheet> {
  late String _text = _read();

  String _read() {
    try {
      final i = widget.core.netInfo();
      if (i['running'] != true) return 'Интернет не запущен.';
      String list(String k) {
        final v = (i[k] as List).cast<String>();
        return v.isEmpty ? '  —' : v.map((e) => '  $e').join('\n');
      }

      return [
        'Узлов на связи: ${i['connected']}',
        'Ретрансляторов: ${i['relays']}',
        'DNS:\n${list('dns')}',
        'Слушаю:\n${list('listen')}',
        'Внешние адреса:\n${list('external')}',
        'Журнал:\n${list('log')}',
      ].join('\n\n');
    } on VerseException catch (e) {
      return 'Ошибка: ${e.message}';
    }
  }

  @override
  Widget build(BuildContext context) {
    return SafeArea(
      child: SizedBox(
        height: MediaQuery.sizeOf(context).height * 0.75,
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      'Интернет: диагностика',
                      style: Theme.of(context).textTheme.titleMedium,
                    ),
                  ),
                  IconButton(
                    tooltip: 'Обновить',
                    icon: const Icon(Icons.refresh),
                    onPressed: () => setState(() => _text = _read()),
                  ),
                  IconButton(
                    tooltip: 'Скопировать',
                    icon: const Icon(Icons.copy),
                    onPressed: () {
                      Clipboard.setData(ClipboardData(text: _text));
                      ScaffoldMessenger.of(context)
                          .showSnackBar(const SnackBar(content: Text('Скопировано')));
                    },
                  ),
                ],
              ),
            ),
            Expanded(
              child: SingleChildScrollView(
                padding: const EdgeInsets.all(16),
                child: SelectableText(
                  _text,
                  style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}
