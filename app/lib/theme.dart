import 'package:material_ui/material_ui.dart';

/// Verse look: strictly black and white, with a silver sheen that slowly
/// runs across the logo and accents.
class VerseTheme {
  static const silver = Color(0xFFBDBDBD);

  static ThemeData dark() => _build(
        const ColorScheme(
          brightness: Brightness.dark,
          primary: Colors.white,
          onPrimary: Colors.black,
          primaryContainer: Color(0xFFEDEDED),
          onPrimaryContainer: Colors.black,
          secondary: silver,
          onSecondary: Colors.black,
          error: Color(0xFFFF5A5A),
          onError: Colors.black,
          surface: Colors.black,
          onSurface: Colors.white,
          onSurfaceVariant: Color(0xFF9E9E9E),
          surfaceContainerHighest: Color(0xFF1C1C1C),
          surfaceContainerHigh: Color(0xFF151515),
          surfaceContainer: Color(0xFF101010),
          outline: Color(0xFF3A3A3A),
          outlineVariant: Color(0xFF262626),
        ),
      );

  static ThemeData light() => _build(
        const ColorScheme(
          brightness: Brightness.light,
          primary: Colors.black,
          onPrimary: Colors.white,
          primaryContainer: Color(0xFF151515),
          onPrimaryContainer: Colors.white,
          secondary: Color(0xFF5E5E5E),
          onSecondary: Colors.white,
          error: Color(0xFFC62828),
          onError: Colors.white,
          surface: Colors.white,
          onSurface: Colors.black,
          onSurfaceVariant: Color(0xFF616161),
          surfaceContainerHighest: Color(0xFFEFEFEF),
          surfaceContainerHigh: Color(0xFFF4F4F4),
          surfaceContainer: Color(0xFFF8F8F8),
          outline: Color(0xFFBDBDBD),
          outlineVariant: Color(0xFFE0E0E0),
        ),
      );

  static ThemeData _build(ColorScheme s) => ThemeData(
        useMaterial3: true,
        colorScheme: s,
        scaffoldBackgroundColor: s.surface,
        appBarTheme: AppBarTheme(
          backgroundColor: s.surface,
          foregroundColor: s.onSurface,
          elevation: 0,
          scrolledUnderElevation: 0,
          centerTitle: false,
        ),
        dividerTheme: DividerThemeData(color: s.outlineVariant),
        floatingActionButtonTheme: FloatingActionButtonThemeData(
          backgroundColor: s.primary,
          foregroundColor: s.onPrimary,
          shape: const CircleBorder(),
        ),
        inputDecorationTheme: InputDecorationTheme(
          filled: true,
          fillColor: s.surfaceContainerHighest,
          border: OutlineInputBorder(
            borderRadius: BorderRadius.circular(24),
            borderSide: BorderSide.none,
          ),
          contentPadding: const EdgeInsets.symmetric(horizontal: 18, vertical: 12),
        ),
        filledButtonTheme: FilledButtonThemeData(
          style: FilledButton.styleFrom(
            minimumSize: const Size.fromHeight(52),
            shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(16)),
            textStyle: const TextStyle(fontWeight: FontWeight.w700, letterSpacing: 1),
          ),
        ),
        snackBarTheme: SnackBarThemeData(
          backgroundColor: s.onSurface,
          contentTextStyle: TextStyle(color: s.surface),
          behavior: SnackBarBehavior.floating,
        ),
      );
}

/// Runs a silver highlight across [child], over and over.
class Shimmer extends StatefulWidget {
  const Shimmer({super.key, required this.child, this.period = const Duration(seconds: 3)});
  final Widget child;
  final Duration period;

  @override
  State<Shimmer> createState() => _ShimmerState();
}

class _ShimmerState extends State<Shimmer> with SingleTickerProviderStateMixin {
  late final AnimationController _c =
      AnimationController(vsync: this, duration: widget.period)..repeat();

  @override
  Widget build(BuildContext context) {
    final dark = Theme.of(context).brightness == Brightness.dark;
    final base = dark ? Colors.white : Colors.black;
    final glint = dark ? const Color(0xFF7A7A7A) : const Color(0xFF9E9E9E);
    return AnimatedBuilder(
      animation: _c,
      child: widget.child,
      builder: (context, child) {
        final t = _c.value * 3 - 1; // sweep from off-left to off-right
        return ShaderMask(
          blendMode: BlendMode.srcIn,
          shaderCallback: (rect) => LinearGradient(
            begin: Alignment(t - 1, -0.3),
            end: Alignment(t + 1, 0.3),
            colors: [base, glint, base],
            stops: const [0.3, 0.5, 0.7],
          ).createShader(rect),
          child: child,
        );
      },
    );
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }
}

/// The VERSE wordmark with the running sheen.
class Wordmark extends StatelessWidget {
  const Wordmark({super.key, this.height = 28});
  final double height;

  @override
  Widget build(BuildContext context) {
    return Shimmer(
      child: Image.asset(
        'assets/brand/wordmark.png',
        height: height,
        filterQuality: FilterQuality.high,
      ),
    );
  }
}
