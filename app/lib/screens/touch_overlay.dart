import 'dart:math';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../src/models.dart';
import '../src/touch.dart';
import '../theme.dart';

/// Set once the core is running; the overlay listens to it.
final touchController = ValueNotifier<TouchController?>(null);

/// Draws touch-to-exchange over the whole app: a soft silver glow along the
/// top edge while a phone is close, and the other person's card under it.
class TouchOverlay extends StatelessWidget {
  const TouchOverlay({super.key, required this.child});
  final Widget child;

  @override
  Widget build(BuildContext context) {
    return ValueListenableBuilder<TouchController?>(
      valueListenable: touchController,
      child: child,
      builder: (context, ctrl, child) {
        if (ctrl == null) return child!;
        return Stack(
          children: [
            child!,
            _TouchLayer(ctrl: ctrl),
          ],
        );
      },
    );
  }
}

class _TouchLayer extends StatefulWidget {
  const _TouchLayer({required this.ctrl});
  final TouchController ctrl;

  @override
  State<_TouchLayer> createState() => _TouchLayerState();
}

class _TouchLayerState extends State<_TouchLayer> {
  TouchPhase _last = TouchPhase.idle;

  @override
  void initState() {
    super.initState();
    widget.ctrl.addListener(_changed);
  }

  void _changed() {
    final p = widget.ctrl.phase;
    if (p != _last) {
      // A small tap in the hand marks each step.
      if (p == TouchPhase.near || p == TouchPhase.offer) HapticFeedback.mediumImpact();
      if (p == TouchPhase.done) HapticFeedback.heavyImpact();
      _last = p;
    }
    setState(() {});
  }

  @override
  void dispose() {
    widget.ctrl.removeListener(_changed);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final ctrl = widget.ctrl;
    final glow = ctrl.phase != TouchPhase.idle;
    final card = ctrl.card;
    return Positioned.fill(
      child: Stack(
        children: [
          Positioned(
            top: 0,
            left: 0,
            right: 0,
            child: IgnorePointer(
              child: AnimatedOpacity(
                opacity: glow ? 1 : 0,
                duration: Duration(milliseconds: glow ? 350 : 900),
                curve: Curves.easeOut,
                child: TouchGlow(strong: ctrl.phase == TouchPhase.done),
              ),
            ),
          ),
          Positioned(
            top: 0,
            left: 0,
            right: 0,
            child: SafeArea(
              bottom: false,
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 380),
                switchInCurve: Curves.easeOutCubic,
                switchOutCurve: Curves.easeInCubic,
                transitionBuilder: (child, a) => FadeTransition(
                  opacity: a,
                  child: SlideTransition(
                    position: Tween(begin: const Offset(0, -0.35), end: Offset.zero).animate(a),
                    child: child,
                  ),
                ),
                child: card == null
                    ? const SizedBox(key: ValueKey('none'), width: double.infinity)
                    : Padding(
                        key: ValueKey(card.peer),
                        padding: const EdgeInsets.fromLTRB(14, 30, 14, 0),
                        child: TouchCardView(
                          card: card,
                          phase: ctrl.phase,
                          onAccept: ctrl.accept,
                          onDismiss: ctrl.dismiss,
                        ),
                      ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// The light along the top edge: a soft silver haze that breathes, with a
/// bright line on the very edge that a glint runs along, like the sheen on
/// the VERSE wordmark.
class TouchGlow extends StatefulWidget {
  const TouchGlow({super.key, this.strong = false});
  final bool strong;

  @override
  State<TouchGlow> createState() => _TouchGlowState();
}

class _TouchGlowState extends State<TouchGlow> with SingleTickerProviderStateMixin {
  late final AnimationController _c = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 2400),
  )..repeat();

  @override
  Widget build(BuildContext context) {
    return RepaintBoundary(
      child: AnimatedBuilder(
        animation: _c,
        builder: (context, _) => CustomPaint(
          size: const Size(double.infinity, 220),
          painter: _GlowPainter(_c.value, widget.strong),
        ),
      ),
    );
  }

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }
}

class _GlowPainter extends CustomPainter {
  _GlowPainter(this.t, this.strong);
  final double t;
  final bool strong;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width;
    final h = size.height;
    final breath = 0.5 + 0.5 * sin(t * 2 * pi);
    final k = strong ? 1.0 : 0.75;

    // Haze: a wide ellipse of light hanging from the top edge.
    final haze = Paint()
      ..shader = RadialGradient(
        center: Alignment.topCenter,
        radius: 1.1,
        colors: [
          Colors.white.withValues(alpha: (0.30 + 0.14 * breath) * k),
          const Color(0xFFBDBDBD).withValues(alpha: (0.10 + 0.05 * breath) * k),
          Colors.transparent,
        ],
        stops: const [0.0, 0.45, 1.0],
      ).createShader(Rect.fromLTWH(0, -h * (0.3 - 0.1 * breath), w, h * 1.25));
    canvas.drawRect(Offset.zero & size, haze);

    // The edge: a thin bright line with a glint sweeping across it.
    final x = (t * 1.6 - 0.3) * w;
    final edge = Paint()
      ..shader = LinearGradient(
        colors: [
          Colors.white.withValues(alpha: 0.25 * k),
          Colors.white.withValues(alpha: 0.95 * k),
          Colors.white.withValues(alpha: 0.25 * k),
        ],
        stops: const [0.0, 0.5, 1.0],
      ).createShader(Rect.fromLTWH(x - w * 0.35, 0, w * 0.7, 3))
      ..maskFilter = const MaskFilter.blur(BlurStyle.normal, 2.5);
    canvas.drawRect(Rect.fromLTWH(0, 0, w, 2.5), edge);
  }

  @override
  bool shouldRepaint(_GlowPainter old) => old.t != t || old.strong != strong;
}

/// The other person's card: picture, name, "about", and the answer buttons.
class TouchCardView extends StatelessWidget {
  const TouchCardView({
    super.key,
    required this.card,
    required this.phase,
    required this.onAccept,
    required this.onDismiss,
  });

  final TouchCard card;
  final TouchPhase phase;
  final VoidCallback onAccept;
  final VoidCallback onDismiss;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final initial = card.name.isEmpty ? '?' : card.name.characters.first.toUpperCase();
    return DecoratedBox(
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(26),
        boxShadow: const [
          BoxShadow(color: Color(0x22FFFFFF), blurRadius: 28, spreadRadius: -6),
          BoxShadow(color: Color(0xCC000000), blurRadius: 24, offset: Offset(0, 10)),
        ],
      ),
      child: Material(
        color: const Color(0xF20D0D0D),
        shape: RoundedRectangleBorder(
          borderRadius: BorderRadius.circular(26),
          side: const BorderSide(color: Color(0x40FFFFFF)),
        ),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(18, 18, 18, 14),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Row(
                children: [
                  Container(
                    padding: const EdgeInsets.all(2),
                    decoration: const BoxDecoration(
                      shape: BoxShape.circle,
                      gradient: SweepGradient(
                        colors: [
                          Colors.white,
                          Color(0xFF6E6E6E),
                          Colors.white,
                          Color(0xFF6E6E6E),
                          Colors.white,
                        ],
                      ),
                    ),
                    child: CircleAvatar(
                      radius: 30,
                      backgroundColor: const Color(0xFF1E1E1E),
                      foregroundColor: Colors.white,
                      backgroundImage: card.avatar == null ? null : MemoryImage(card.avatar!),
                      child: card.avatar == null
                          ? Text(
                              initial,
                              style: theme.textTheme.headlineSmall?.copyWith(
                                fontWeight: FontWeight.w800,
                              ),
                            )
                          : null,
                    ),
                  ),
                  const SizedBox(width: 14),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          'РЯДОМ',
                          style: theme.textTheme.labelSmall?.copyWith(
                            color: Colors.white54,
                            letterSpacing: 2.4,
                            fontWeight: FontWeight.w700,
                          ),
                        ),
                        const SizedBox(height: 2),
                        Shimmer(
                          child: Text(
                            card.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.titleLarge?.copyWith(
                              fontWeight: FontWeight.w800,
                            ),
                          ),
                        ),
                        if (card.about.isNotEmpty)
                          Text(
                            card.about,
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodyMedium?.copyWith(color: Colors.white70),
                          ),
                      ],
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 14),
              AnimatedSize(duration: const Duration(milliseconds: 220), child: _footer(context)),
            ],
          ),
        ),
      ),
    );
  }

  Widget _footer(BuildContext context) {
    final muted = Theme.of(context).textTheme.bodyMedium?.copyWith(color: Colors.white70);
    switch (phase) {
      case TouchPhase.done:
        return Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            const Icon(Icons.check_circle, color: Colors.white),
            const SizedBox(width: 8),
            Flexible(child: Text('${card.name} теперь в контактах', style: muted)),
          ],
        );
      case TouchPhase.waiting:
        return Row(
          children: [
            const SizedBox(
              width: 18,
              height: 18,
              child: CircularProgressIndicator(strokeWidth: 2, color: Colors.white),
            ),
            const SizedBox(width: 12),
            Expanded(child: Text('Ждём, когда ${card.name} подтвердит', style: muted)),
            TextButton(onPressed: onDismiss, child: const Text('Скрыть')),
          ],
        );
      default:
        final hint = card.isContact
            ? 'Уже в контактах. Обменяться ещё раз?'
            : card.accept
            ? '${card.name} хочет обменяться контактами'
            : 'Обменяться контактами?';
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(hint, style: muted),
            const SizedBox(height: 10),
            Row(
              children: [
                Expanded(
                  child: OutlinedButton(
                    onPressed: onDismiss,
                    style: OutlinedButton.styleFrom(
                      foregroundColor: Colors.white,
                      side: const BorderSide(color: Colors.white38),
                      shape: const StadiumBorder(),
                    ),
                    child: const Text('Не сейчас'),
                  ),
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: FilledButton(
                    onPressed: onAccept,
                    style: FilledButton.styleFrom(
                      backgroundColor: Colors.white,
                      foregroundColor: Colors.black,
                      shape: const StadiumBorder(),
                    ),
                    child: Text(
                      'Обменяться',
                      style: Theme.of(context).textTheme.labelLarge
                          ?.copyWith(color: Colors.black, fontWeight: FontWeight.w800),
                    ),
                  ),
                ),
              ],
            ),
          ],
        );
    }
  }
}
