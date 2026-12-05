import 'package:material_ui/material_ui.dart';

import '../src/updater.dart';
import '../theme.dart';

/// Checks for a new release on launch and, when there is one, covers the app
/// with an "update needed" card. A mandatory update can't be dismissed.
class UpdateGate extends StatefulWidget {
  const UpdateGate({super.key, required this.child});
  final Widget child;

  @override
  State<UpdateGate> createState() => _UpdateGateState();
}

class _UpdateGateState extends State<UpdateGate> with WidgetsBindingObserver {
  UpdateInfo? _info;
  bool _dismissed = false;
  bool _busy = false;
  double? _progress;
  String? _message;
  DateTime? _lastCheck;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _check();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // Coming back to the app (also after granting the install permission):
    // look again, but not more often than every few hours.
    if (state != AppLifecycleState.resumed || _busy) return;
    final last = _lastCheck;
    if (last == null ||
        DateTime.now().difference(last) > const Duration(hours: 3)) {
      _check();
    }
  }

  Future<void> _check() async {
    _lastCheck = DateTime.now();
    final info = await Updater.check();
    if (!mounted || info == null) return;
    setState(() {
      _info = info;
      _dismissed = false;
    });
  }

  Future<void> _update() async {
    final info = _info!;
    setState(() {
      _busy = true;
      _progress = 0;
      _message = null;
    });
    try {
      final file = await Updater.download(info, (p) {
        if (mounted) setState(() => _progress = p);
      });
      if (mounted) setState(() => _progress = null);
      final note = await Updater.install(file);
      if (mounted) {
        setState(
          () => _message = note ?? 'Подтвердите обновление в окне системы.',
        );
      }
    } catch (e) {
      if (mounted) setState(() => _message = 'Не получилось обновить: $e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final info = _info;
    final show = info != null && !(_dismissed && !info.mandatory);
    return Stack(
      children: [
        widget.child,
        if (show) ...[
          const ModalBarrier(dismissible: false, color: Colors.black87),
          Center(child: _card(context, info)),
        ],
      ],
    );
  }

  Widget _card(BuildContext context, UpdateInfo info) {
    final theme = Theme.of(context);
    return ConstrainedBox(
      constraints: const BoxConstraints(maxWidth: 420),
      child: Card(
        margin: const EdgeInsets.all(24),
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              const Center(child: Wordmark(height: 32)),
              const SizedBox(height: 20),
              Text(
                info.mandatory
                    ? 'Необходимо обновить приложение'
                    : 'Доступно обновление',
                style: theme.textTheme.titleLarge,
                textAlign: TextAlign.center,
              ),
              const SizedBox(height: 8),
              Text(
                'Версия ${info.version} (у вас ${Updater.currentVersion}).',
                textAlign: TextAlign.center,
                style: theme.textTheme.bodyMedium,
              ),
              if (info.notes.trim().isNotEmpty) ...[
                const SizedBox(height: 16),
                ConstrainedBox(
                  constraints: const BoxConstraints(maxHeight: 200),
                  child: SingleChildScrollView(child: Text(info.notes.trim())),
                ),
              ],
              const SizedBox(height: 20),
              if (_busy) ...[
                LinearProgressIndicator(value: _progress),
                const SizedBox(height: 8),
                Text(
                  _progress == null
                      ? 'Устанавливаем…'
                      : 'Загрузка ${(_progress! * 100).round()}%',
                  textAlign: TextAlign.center,
                ),
              ] else
                FilledButton(onPressed: _update, child: const Text('Обновить')),
              if (_message != null) ...[
                const SizedBox(height: 12),
                Text(_message!, textAlign: TextAlign.center),
              ],
              if (!info.mandatory && !_busy)
                TextButton(
                  onPressed: () => setState(() => _dismissed = true),
                  child: const Text('Позже'),
                ),
            ],
          ),
        ),
      ),
    );
  }
}
