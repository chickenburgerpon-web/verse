import 'package:material_ui/material_ui.dart';

import 'screens/home.dart';
import 'screens/name.dart';
import 'screens/update_gate.dart';
import 'src/core.dart';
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

class _VerseAppState extends State<VerseApp> {
  late final Future<VerseCore> _core = VerseCore.start();

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Verse',
      debugShowCheckedModeBanner: false,
      theme: VerseTheme.light(),
      darkTheme: VerseTheme.dark(),
      themeMode: ThemeMode.dark,
      // The update check runs on its own, so even a core that fails to start
      // (an old bug, say) can be fixed by updating.
      builder: (context, child) => UpdateGate(child: child!),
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
