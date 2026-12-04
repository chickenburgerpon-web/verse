import 'package:material_ui/material_ui.dart';

import 'screens/home.dart';
import 'screens/name.dart';
import 'src/core.dart';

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
      theme: ThemeData(colorSchemeSeed: const Color(0xFF3D5AFE), useMaterial3: true),
      darkTheme: ThemeData(
        colorSchemeSeed: const Color(0xFF3D5AFE),
        brightness: Brightness.dark,
        useMaterial3: true,
      ),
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
            return const Scaffold(body: Center(child: CircularProgressIndicator()));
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
