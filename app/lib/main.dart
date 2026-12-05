import 'dart:io';

import 'package:material_ui/material_ui.dart';

import 'screens/call.dart';
import 'screens/home.dart';
import 'screens/name.dart';
import 'screens/touch_overlay.dart';
import 'screens/update_gate.dart';
import 'src/call.dart';
import 'src/core.dart';
import 'src/touch.dart';
import 'theme.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const VerseApp());
}

class VerseApp extends StatefulWidget {
  const VerseApp({super.key});

  @override
  State<VerseApp> createState() => _VerseAppState();
}

class _VerseAppState extends State<VerseApp> with WidgetsBindingObserver {
  VerseCore? _started;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  /// Touch to exchange measures Bluetooth signal only while Verse is open.
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _started?.setProximity(state == AppLifecycleState.resumed);
  }

  late final Future<VerseCore> _core = VerseCore.start().then((core) {
    if (Platform.isAndroid || Platform.isIOS) {
      _started = core;
      touchController.value = TouchController(core);
      // Bluetooth starts later (home screen); the native side remembers this.
      core.setProximity(true);
    }
    final calls = CallManager(core);
    calls.incoming.listen((call) {
      final name = core.contacts().where((c) => c.id == call.peer).firstOrNull?.name ?? 'Контакт';
      openCallScreen(call, calls, name);
    });
    return core;
  });

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Verse',
      navigatorKey: callNavigator,
      debugShowCheckedModeBanner: false,
      theme: VerseTheme.light(),
      darkTheme: VerseTheme.dark(),
      themeMode: ThemeMode.dark,
      // The update check runs on its own, so even a core that fails to start
      // (an old bug, say) can be fixed by updating.
      builder: (context, child) => UpdateGate(child: TouchOverlay(child: child!)),
      home: FutureBuilder<VerseCore>(
        future: _core,
        builder: (context, snap) {
          if (snap.hasError) {
            return Scaffold(
              body: Center(
                child: Padding(
                  padding: const EdgeInsets.all(24),
                  child: Text('Не удалось запустить Verse:\n${snap.error}'),
                ),
              ),
            );
          }
          final core = snap.data;
          if (core == null) {
            return const Scaffold(body: Center(child: Wordmark(height: 48)));
          }
          return ListenableBuilder(
            listenable: core,
            builder: (context, _) =>
                core.me().name == null ? NameScreen(core: core) : HomeScreen(core: core),
          );
        },
      ),
    );
  }
}
