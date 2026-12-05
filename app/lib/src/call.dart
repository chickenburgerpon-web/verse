import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_webrtc/flutter_webrtc.dart';

import 'core.dart';

/// Where a call is.
enum CallPhase {
  /// We are calling, the other side has not answered yet.
  calling,

  /// Someone is calling us.
  incoming,

  /// Answered, media is being connected.
  connecting,

  /// Talking.
  active,

  /// Over; [Call.endReason] says why.
  ended,
}

/// One audio call with optional screen sharing, Discord style.
///
/// Media goes straight between the two devices with WebRTC (Opus audio,
/// SRTP encrypted). The offer, the answer and the network candidates travel
/// as Verse signals, so they are end-to-end encrypted like messages and work
/// over Wi‑Fi, Bluetooth relays or the internet, with no call server.
class Call extends ChangeNotifier {
  Call._(this._mgr, this.id, this.peer, this.outgoing, this.phase);

  final CallManager _mgr;
  final String id;

  /// Contact id of the other side.
  final String peer;
  final bool outgoing;
  CallPhase phase;
  String? endReason;
  DateTime? startedAt;

  // Our controls.
  bool micMuted = false;
  bool deafened = false;
  bool sharingScreen = false;
  bool speakerOn = false;

  // What the other side told us.
  bool peerMicMuted = false;
  bool peerDeafened = false;
  bool peerSharing = false;

  /// Shows the other side's screen when they share it.
  final RTCVideoRenderer remoteVideo = RTCVideoRenderer();
  bool _rendererReady = false;

  RTCPeerConnection? _pc;
  MediaStream? _mic;
  MediaStream? _screen;
  MediaStream? _remoteStream;
  final List<MediaStreamTrack> _remoteAudio = [];
  RTCRtpSender? _videoSender;
  final List<RTCIceCandidate> _pendingIce = [];
  Map<String, dynamic>? _offer;
  bool _remoteSet = false;
  bool _micMutedBeforeDeafen = false;
  Timer? _ringTimeout;
  Timer? _vibrate;

  bool get isOver => phase == CallPhase.ended;

  // ---- controls -------------------------------------------------------

  /// Mute or unmute our microphone. Unmuting also undeafens, like Discord.
  void toggleMic() {
    if (deafened) {
      _setDeafened(false);
      _setMic(false);
    } else {
      _setMic(!micMuted);
    }
    _sendState();
    notifyListeners();
  }

  /// Turn off the sound and the microphone together, and back on.
  void toggleDeafen() {
    if (deafened) {
      _setDeafened(false);
      _setMic(_micMutedBeforeDeafen);
    } else {
      _micMutedBeforeDeafen = micMuted;
      _setDeafened(true);
      _setMic(true);
    }
    _sendState();
    notifyListeners();
  }

  /// Phones only: loudspeaker or earpiece.
  Future<void> toggleSpeaker() async {
    speakerOn = !speakerOn;
    notifyListeners();
    try {
      await Helper.setSpeakerphoneOn(speakerOn);
    } catch (e) {
      debugPrint('speaker: $e');
    }
  }

  void _setMic(bool muted) {
    micMuted = muted;
    for (final t in _mic?.getAudioTracks() ?? const <MediaStreamTrack>[]) {
      t.enabled = !muted;
    }
  }

  void _setDeafened(bool on) {
    deafened = on;
    for (final t in _remoteAudio) {
      t.enabled = !on;
    }
  }

  /// Whether this device can share its screen at all.
  static bool get canShareScreen => !Platform.isIOS;

  /// Desktop: the screens and windows to choose from.
  static Future<List<DesktopCapturerSource>> screenSources() => desktopCapturer.getSources(
    types: [SourceType.Screen, SourceType.Window],
    thumbnailSize: ThumbnailSize(320, 180),
  );

  /// Start showing our screen. On desktops pass the screen or window the
  /// user picked; on Android the system asks.
  Future<void> startScreenShare({DesktopCapturerSource? source}) async {
    if (sharingScreen || _pc == null) return;
    try {
      MediaStream stream;
      if (Platform.isAndroid) {
        if (!await Helper.requestCapturePermission()) return;
        // Android 14+: the capture needs a running mediaProjection service.
        await CallManager._native('start', {'screen': true});
        stream = await navigator.mediaDevices.getDisplayMedia({'video': true, 'audio': false});
      } else {
        stream = await navigator.mediaDevices.getDisplayMedia({
          'video': {
            if (source != null) 'deviceId': {'exact': source.id},
            'mandatory': {'frameRate': 30.0},
          },
          'audio': false,
        });
      }
      final track = stream.getVideoTracks().first;
      track.onEnded = () => stopScreenShare();
      await _videoSender?.replaceTrack(track);
      _screen = stream;
      sharingScreen = true;
      _sendState();
      notifyListeners();
    } catch (e) {
      debugPrint('screen share: $e');
      if (Platform.isAndroid) await CallManager._native('start', {'screen': false});
      rethrow;
    }
  }

  Future<void> stopScreenShare() async {
    if (!sharingScreen) return;
    sharingScreen = false;
    await _videoSender?.replaceTrack(null);
    for (final t in _screen?.getTracks() ?? const <MediaStreamTrack>[]) {
      await t.stop();
    }
    await _screen?.dispose();
    _screen = null;
    if (Platform.isAndroid && !isOver) await CallManager._native('start', {'screen': false});
    _sendState();
    notifyListeners();
  }

  /// Pick up an incoming call.
  Future<void> accept() async {
    if (phase != CallPhase.incoming) return;
    _stopRinging();
    phase = CallPhase.connecting;
    notifyListeners();
    try {
      await _setUp();
      if (isOver) return unawaited(_release());
      final pc = _pc!;
      await pc.setRemoteDescription(
        RTCSessionDescription(_offer!['sdp'] as String, _offer!['type'] as String),
      );
      _remoteSet = true;
      // The caller offered a video slot for screen sharing: we may send on it too.
      for (final t in await pc.getTransceivers()) {
        if (t.receiver.track?.kind == 'video') {
          await t.setDirection(TransceiverDirection.SendRecv);
          _videoSender = t.sender;
        }
      }
      for (final track in _mic!.getAudioTracks()) {
        await pc.addTrack(track, _mic!);
      }
      final answer = await pc.createAnswer();
      await pc.setLocalDescription(answer);
      _send({'t': 'answer', 'sdp': answer.sdp, 'type': answer.type});
      await _flushIce();
      _sendState();
    } catch (e) {
      debugPrint('accept: $e');
      _finish('Не удалось подключить звонок', notify: true);
    }
  }

  /// Hang up, decline or cancel.
  void hangUp() {
    if (isOver) return;
    final reason = switch (phase) {
      CallPhase.incoming => 'Вы отклонили звонок',
      CallPhase.calling => 'Звонок отменён',
      _ => 'Звонок завершён',
    };
    _send({'t': 'end', 'why': phase == CallPhase.incoming ? 'declined' : 'hangup'});
    _finish(reason);
  }

  // ---- setup ----------------------------------------------------------

  static const _iceServers = {
    'iceServers': [
      // Only tell each side its public address; media never goes through
      // them. Devices on the same Wi‑Fi connect without any of these.
      {'urls': 'stun:stun.l.google.com:19302'},
      {'urls': 'stun:stun.cloudflare.com:3478'},
      {'urls': 'stun:stun.nextcloud.com:443'},
    ],
    'sdpSemantics': 'unified-plan',
  };

  Future<void> _setUp() async {
    await remoteVideo.initialize();
    _rendererReady = true;
    _mic = await navigator.mediaDevices.getUserMedia({
      'audio': {'echoCancellation': true, 'noiseSuppression': true, 'autoGainControl': true},
      'video': false,
    });
    _setMic(micMuted);
    if (Platform.isAndroid) await CallManager._native('start', {'screen': false});
    final pc = await createPeerConnection(_iceServers);
    _pc = pc;
    pc.onIceCandidate = (c) {
      if (c.candidate == null) return;
      _send({
        't': 'ice',
        'c': {'candidate': c.candidate, 'mid': c.sdpMid, 'line': c.sdpMLineIndex},
      });
    };
    pc.onTrack = _onTrack;
    pc.onConnectionState = (s) {
      switch (s) {
        case RTCPeerConnectionState.RTCPeerConnectionStateConnected:
          if (phase != CallPhase.active) {
            phase = CallPhase.active;
            startedAt ??= DateTime.now();
            notifyListeners();
          }
        case RTCPeerConnectionState.RTCPeerConnectionStateFailed:
          _send({'t': 'end', 'why': 'failed'});
          _finish('Не удалось соединиться напрямую', notify: true);
        default:
          break;
      }
    };
  }

  Future<void> _onTrack(RTCTrackEvent e) async {
    final track = e.track;
    if (track.kind == 'audio') {
      track.enabled = !deafened;
      _remoteAudio.add(track);
      return;
    }
    if (e.streams.isNotEmpty) {
      _remoteStream = e.streams.first;
    } else {
      _remoteStream ??= await createLocalMediaStream('remote-screen');
      await _remoteStream!.addTrack(track);
    }
    if (_rendererReady) remoteVideo.srcObject = _remoteStream;
    notifyListeners();
  }

  Future<void> _startOutgoing() async {
    try {
      await _setUp();
      if (isOver) return unawaited(_release());
      final pc = _pc!;
      for (final track in _mic!.getAudioTracks()) {
        await pc.addTrack(track, _mic!);
      }
      // A video slot from the start, empty until someone shares a screen:
      // then sharing is a track swap and needs no new offer/answer.
      final video = await pc.addTransceiver(
        kind: RTCRtpMediaType.RTCRtpMediaTypeVideo,
        init: RTCRtpTransceiverInit(direction: TransceiverDirection.SendRecv),
      );
      _videoSender = video.sender;
      final offer = await pc.createOffer();
      await pc.setLocalDescription(offer);
      if (!_send({'t': 'offer', 'sdp': offer.sdp, 'type': offer.type})) {
        _finish('Контакт сейчас не в сети', notify: true);
        return;
      }
      _ringTimeout = Timer(const Duration(seconds: 45), () {
        if (phase == CallPhase.calling) {
          _send({'t': 'end', 'why': 'timeout'});
          _finish('Не отвечает', notify: true);
        }
      });
    } catch (e) {
      debugPrint('call: $e');
      _finish(
        e.toString().contains('ermission') ? 'Нет доступа к микрофону' : 'Не удалось начать звонок',
        notify: true,
      );
    }
  }

  // ---- signals --------------------------------------------------------

  bool _send(Map<String, dynamic> msg) {
    msg['id'] = id;
    try {
      return _mgr._core.sendSignal(peer, jsonEncode(msg));
    } on VerseException catch (e) {
      debugPrint('signal: ${e.message}');
      return false;
    }
  }

  void _sendState() {
    if (_pc == null || isOver) return;
    _send({'t': 'state', 'mic': micMuted, 'deaf': deafened, 'screen': sharingScreen});
  }

  Future<void> _onSignal(Map<String, dynamic> m) async {
    switch (m['t']) {
      case 'ringing':
        if (phase == CallPhase.calling) notifyListeners();
      case 'answer':
        if (phase != CallPhase.calling || _pc == null) return;
        _ringTimeout?.cancel();
        phase = CallPhase.connecting;
        notifyListeners();
        await _pc!.setRemoteDescription(
          RTCSessionDescription(m['sdp'] as String, m['type'] as String),
        );
        _remoteSet = true;
        await _flushIce();
        _sendState();
      case 'ice':
        final c = m['c'] as Map<String, dynamic>;
        _pendingIce.add(
          RTCIceCandidate(c['candidate'] as String?, c['mid'] as String?, c['line'] as int?),
        );
        await _flushIce();
      case 'state':
        peerMicMuted = m['mic'] == true;
        peerDeafened = m['deaf'] == true;
        peerSharing = m['screen'] == true;
        notifyListeners();
      case 'end':
        final why = switch (m['why']) {
          'declined' => 'Звонок отклонён',
          'busy' => 'Контакт занят другим звонком',
          'timeout' when phase == CallPhase.incoming => 'Пропущенный звонок',
          'failed' => 'Не удалось соединиться напрямую',
          _ when phase == CallPhase.incoming => 'Пропущенный звонок',
          _ => 'Звонок завершён',
        };
        _finish(why, notify: true);
    }
  }

  Future<void> _flushIce() async {
    final pc = _pc;
    if (pc == null || !_remoteSet) return;
    final list = List.of(_pendingIce);
    _pendingIce.clear();
    for (final c in list) {
      try {
        await pc.addCandidate(c);
      } catch (e) {
        debugPrint('ice: $e');
      }
    }
  }

  // ---- ringing and teardown ---------------------------------------------

  void _startRinging() {
    if (!(Platform.isAndroid || Platform.isIOS)) return;
    HapticFeedback.vibrate();
    _vibrate = Timer.periodic(const Duration(milliseconds: 1500), (_) => HapticFeedback.vibrate());
  }

  void _stopRinging() {
    _vibrate?.cancel();
    _vibrate = null;
  }

  void _finish(String reason, {bool notify = true}) {
    if (isOver) return;
    phase = CallPhase.ended;
    endReason = reason;
    _ringTimeout?.cancel();
    _stopRinging();
    _mgr._ended(this);
    unawaited(_release());
    if (notify) notifyListeners();
  }

  Future<void> _release() async {
    sharingScreen = false;
    for (final s in [_screen, _mic]) {
      for (final t in s?.getTracks() ?? const <MediaStreamTrack>[]) {
        await t.stop();
      }
      await s?.dispose();
    }
    _screen = null;
    _mic = null;
    await _pc?.close();
    _pc = null;
    if (_rendererReady) {
      remoteVideo.srcObject = null;
    }
    if (Platform.isAndroid) await CallManager._native('stop');
  }

  @override
  void dispose() {
    if (_rendererReady) remoteVideo.dispose();
    super.dispose();
  }
}

/// Owns the current call and routes call signals to it.
class CallManager extends ChangeNotifier {
  CallManager(this._core) {
    _sub = _core.signals.listen(_onSignal);
    instance = this;
  }

  /// The app's call manager, once Verse has started.
  static CallManager? instance;

  final VerseCore _core;
  late final StreamSubscription<(String, String)> _sub;

  /// The call on screen, if any (also an ended one until it is dismissed).
  Call? current;

  /// Fires when a call comes in, so the app can open the call screen.
  final _incoming = StreamController<Call>.broadcast();
  Stream<Call> get incoming => _incoming.stream;

  static const _channel = MethodChannel('verse/call');

  static Future<void> _native(String method, [Map<String, dynamic>? args]) async {
    try {
      await _channel.invokeMethod<void>(method, args);
    } catch (e) {
      debugPrint('call service $method: $e');
    }
  }

  bool get busy => current != null && !current!.isOver;

  /// Call a contact. Returns null if a call is already going on.
  Call? start(String peer) {
    if (busy) return null;
    final rnd = Random.secure();
    final id = List.generate(8, (_) => rnd.nextInt(256).toRadixString(16).padLeft(2, '0')).join();
    final call = Call._(this, id, peer, true, CallPhase.calling);
    current = call;
    notifyListeners();
    unawaited(call._startOutgoing());
    return call;
  }

  void _onSignal((String, String) s) {
    final (peer, data) = s;
    Map<String, dynamic> m;
    try {
      m = jsonDecode(data) as Map<String, dynamic>;
    } catch (_) {
      return;
    }
    final id = m['id'];
    if (id is! String) return;
    final call = current;
    if (call != null && call.id == id && call.peer == peer) {
      unawaited(call._onSignal(m));
      return;
    }
    if (m['t'] != 'offer') return;
    if (busy) {
      _core.sendSignal(peer, jsonEncode({'t': 'end', 'id': id, 'why': 'busy'}));
      return;
    }
    final incoming = Call._(this, id, peer, false, CallPhase.incoming).._offer = m;
    current = incoming;
    incoming._send({'t': 'ringing'});
    incoming._startRinging();
    // Nobody picks up: stop ringing on our side too.
    incoming._ringTimeout = Timer(const Duration(seconds: 50), () {
      if (incoming.phase == CallPhase.incoming) incoming._finish('Пропущенный звонок');
    });
    notifyListeners();
    _incoming.add(incoming);
  }

  void _ended(Call call) => notifyListeners();

  /// Forget an ended call once its screen is closed.
  void dismiss(Call call) {
    if (current == call && call.isOver) {
      current = null;
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _sub.cancel();
    current?.hangUp();
    _incoming.close();
    super.dispose();
  }
}
