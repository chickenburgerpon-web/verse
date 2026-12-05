import 'dart:async';
import 'dart:io';

import 'package:flutter_webrtc/flutter_webrtc.dart';
import 'package:material_ui/material_ui.dart';

import '../src/call.dart';

/// Full-screen call: the other side's screen when they share it, otherwise
/// their initial; Discord-style controls at the bottom.
class CallScreen extends StatefulWidget {
  const CallScreen({super.key, required this.call, required this.manager, required this.name});
  final Call call;
  final CallManager manager;
  final String name;

  @override
  State<CallScreen> createState() => _CallScreenState();
}

class _CallScreenState extends State<CallScreen> {
  Timer? _clock;
  Timer? _close;

  Call get call => widget.call;

  @override
  void initState() {
    super.initState();
    call.addListener(_changed);
    _clock = Timer.periodic(const Duration(seconds: 1), (_) {
      if (call.phase == CallPhase.active) setState(() {});
    });
    _changed();
  }

  void _changed() {
    if (!mounted) return;
    setState(() {});
    if (call.isOver && _close == null) {
      _close = Timer(const Duration(seconds: 2), () {
        if (mounted) Navigator.of(context).maybePop();
      });
    }
  }

  @override
  void dispose() {
    _clock?.cancel();
    _close?.cancel();
    call.removeListener(_changed);
    if (call.isOver) {
      widget.manager.dismiss(call);
      call.dispose();
    }
    super.dispose();
  }

  String get _status {
    switch (call.phase) {
      case CallPhase.calling:
        return 'Вызов…';
      case CallPhase.incoming:
        return 'Входящий звонок';
      case CallPhase.connecting:
        return 'Подключение…';
      case CallPhase.active:
        final d = DateTime.now().difference(call.startedAt ?? DateTime.now());
        final m = d.inMinutes.toString().padLeft(2, '0');
        final s = (d.inSeconds % 60).toString().padLeft(2, '0');
        return d.inHours > 0 ? '${d.inHours}:$m:$s' : '$m:$s';
      case CallPhase.ended:
        return call.endReason ?? 'Звонок завершён';
    }
  }

  Future<void> _toggleScreen() async {
    if (call.sharingScreen) {
      await call.stopScreenShare();
      return;
    }
    DesktopCapturerSource? source;
    if (!(Platform.isAndroid || Platform.isIOS)) {
      source = await _pickSource();
      if (source == null) return;
    }
    try {
      await call.startScreenShare(source: source);
    } catch (e) {
      if (!mounted) return;
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('Не удалось начать демонстрацию экрана')));
    }
  }

  Future<DesktopCapturerSource?> _pickSource() async {
    List<DesktopCapturerSource> sources;
    try {
      sources = await Call.screenSources();
    } catch (_) {
      sources = [];
    }
    if (!mounted) return null;
    if (sources.isEmpty) {
      ScaffoldMessenger.of(context)
          .showSnackBar(const SnackBar(content: Text('Не нашлось экранов для показа')));
      return null;
    }
    return showDialog<DesktopCapturerSource>(
      context: context,
      builder: (ctx) => AlertDialog(
        title: const Text('Что показать?'),
        content: SizedBox(
          width: 560,
          height: 400,
          child: GridView.count(
            crossAxisCount: 2,
            mainAxisSpacing: 12,
            crossAxisSpacing: 12,
            childAspectRatio: 16 / 11,
            children: [
              for (final s in sources)
                InkWell(
                  borderRadius: BorderRadius.circular(8),
                  onTap: () => Navigator.pop(ctx, s),
                  child: Column(
                    children: [
                      Expanded(
                        child: Container(
                          decoration: BoxDecoration(
                            color: Colors.black,
                            borderRadius: BorderRadius.circular(8),
                            border: Border.all(color: Colors.white24),
                          ),
                          clipBehavior: Clip.antiAlias,
                          child: s.thumbnail == null
                              ? Icon(
                                  s.type == SourceType.Screen ? Icons.monitor : Icons.web_asset,
                                  size: 40,
                                )
                              : Image.memory(
                                  s.thumbnail!,
                                  fit: BoxFit.contain,
                                  gaplessPlayback: true,
                                ),
                        ),
                      ),
                      const SizedBox(height: 4),
                      Text(
                        s.type == SourceType.Screen ? 'Весь экран' : s.name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                      ),
                    ],
                  ),
                ),
            ],
          ),
        ),
        actions: [TextButton(onPressed: () => Navigator.pop(ctx), child: const Text('Отмена'))],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final phone = Platform.isAndroid || Platform.isIOS;
    final inCall = call.phase == CallPhase.connecting || call.phase == CallPhase.active;
    final showVideo = call.peerSharing && inCall;

    final peerBadges = [
      if (call.peerDeafened)
        const Icon(Icons.headset_off, size: 18)
      else if (call.peerMicMuted)
        const Icon(Icons.mic_off, size: 18),
    ];

    return Scaffold(
      backgroundColor: Colors.black,
      body: SafeArea(
        child: Column(
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 16, 16, 8),
              child: Column(
                children: [
                  Row(
                    mainAxisAlignment: MainAxisAlignment.center,
                    children: [
                      Flexible(
                        child: Text(
                          widget.name,
                          style: theme.textTheme.titleLarge?.copyWith(color: Colors.white),
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      if (peerBadges.isNotEmpty) ...[const SizedBox(width: 8), ...peerBadges],
                    ],
                  ),
                  const SizedBox(height: 4),
                  Text(_status, style: theme.textTheme.bodyMedium?.copyWith(color: Colors.white70)),
                ],
              ),
            ),
            Expanded(
              child: showVideo
                  ? Padding(
                      padding: const EdgeInsets.all(8),
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(12),
                        child: Container(
                          color: const Color(0xFF111111),
                          child: RTCVideoView(
                            call.remoteVideo,
                            objectFit: RTCVideoViewObjectFit.RTCVideoViewObjectFitContain,
                          ),
                        ),
                      ),
                    )
                  : Center(
                      child: _Avatar(name: widget.name, speaking: call.phase == CallPhase.active),
                    ),
            ),
            if (call.sharingScreen)
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: Chip(
                  avatar: const Icon(Icons.screen_share, size: 18),
                  label: const Text('Вы показываете экран'),
                ),
              ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 24),
              child: call.phase == CallPhase.incoming
                  ? Row(
                      mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                      children: [
                        _RoundButton(
                          icon: Icons.call_end,
                          label: 'Отклонить',
                          color: const Color(0xFFE53935),
                          onTap: call.hangUp,
                        ),
                        _RoundButton(
                          icon: Icons.call,
                          label: 'Ответить',
                          color: const Color(0xFF43A047),
                          onTap: call.accept,
                        ),
                      ],
                    )
                  : Wrap(
                      alignment: WrapAlignment.center,
                      spacing: 16,
                      runSpacing: 12,
                      children: [
                        _RoundButton(
                          icon: call.micMuted ? Icons.mic_off : Icons.mic,
                          label: call.micMuted ? 'Микр. выкл' : 'Микрофон',
                          active: call.micMuted,
                          onTap: call.isOver ? null : call.toggleMic,
                        ),
                        _RoundButton(
                          icon: call.deafened ? Icons.headset_off : Icons.headset,
                          label: call.deafened ? 'Звук выкл' : 'Звук',
                          active: call.deafened,
                          onTap: call.isOver ? null : call.toggleDeafen,
                        ),
                        if (Call.canShareScreen)
                          _RoundButton(
                            icon: call.sharingScreen ? Icons.stop_screen_share : Icons.screen_share,
                            label: call.sharingScreen ? 'Остановить' : 'Экран',
                            active: call.sharingScreen,
                            onTap: inCall ? _toggleScreen : null,
                          ),
                        if (phone)
                          _RoundButton(
                            icon: call.speakerOn ? Icons.volume_up : Icons.hearing,
                            label: call.speakerOn ? 'Динамик' : 'Ухо',
                            active: call.speakerOn,
                            onTap: call.isOver ? null : call.toggleSpeaker,
                          ),
                        _RoundButton(
                          icon: Icons.call_end,
                          label: 'Завершить',
                          color: const Color(0xFFE53935),
                          onTap: call.isOver ? null : call.hangUp,
                        ),
                      ],
                    ),
            ),
          ],
        ),
      ),
    );
  }
}

class _Avatar extends StatelessWidget {
  const _Avatar({required this.name, required this.speaking});
  final String name;
  final bool speaking;

  @override
  Widget build(BuildContext context) {
    final letter = name.isEmpty ? '?' : name.characters.first.toUpperCase();
    return Container(
      width: 140,
      height: 140,
      alignment: Alignment.center,
      decoration: BoxDecoration(
        shape: BoxShape.circle,
        color: const Color(0xFF1C1C1C),
        border: Border.all(color: speaking ? Colors.white : Colors.white24, width: 3),
      ),
      child: Text(
        letter,
        style: const TextStyle(fontSize: 56, fontWeight: FontWeight.w900, color: Colors.white),
      ),
    );
  }
}

class _RoundButton extends StatelessWidget {
  const _RoundButton({
    required this.icon,
    required this.label,
    required this.onTap,
    this.active = false,
    this.color,
  });
  final IconData icon;
  final String label;
  final VoidCallback? onTap;
  final bool active;
  final Color? color;

  @override
  Widget build(BuildContext context) {
    final bg = color ?? (active ? Colors.white : const Color(0xFF2A2A2A));
    final fg = color != null ? Colors.white : (active ? Colors.black : Colors.white);
    return Opacity(
      opacity: onTap == null ? 0.4 : 1,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Material(
            color: bg,
            shape: const CircleBorder(),
            child: InkWell(
              customBorder: const CircleBorder(),
              onTap: onTap,
              child: SizedBox(width: 60, height: 60, child: Icon(icon, color: fg, size: 28)),
            ),
          ),
          const SizedBox(height: 6),
          Text(label, style: const TextStyle(color: Colors.white70, fontSize: 12)),
        ],
      ),
    );
  }
}

/// Lets incoming calls open their screen from anywhere in the app.
final callNavigator = GlobalKey<NavigatorState>();

/// Show the screen of [call] on top of whatever is open.
void openCallScreen(Call call, CallManager manager, String name) {
  callNavigator.currentState?.push(
    MaterialPageRoute<void>(
      builder: (_) => CallScreen(call: call, manager: manager, name: name),
    ),
  );
}
