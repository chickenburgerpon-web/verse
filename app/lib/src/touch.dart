import 'dart:async';

import 'package:flutter/foundation.dart';

import 'core.dart';
import 'models.dart';

/// Where a touch exchange stands, for the overlay.
enum TouchPhase {
  /// Nobody is close.
  idle,

  /// A phone is right next to ours; waiting for its card.
  near,

  /// Their card is on screen; we have not answered.
  offer,

  /// We said yes; waiting for them.
  waiting,

  /// Both said yes: they are in our contacts.
  done,
}

/// Touch to exchange contacts: hold two phones back to back and each shows
/// the other's card.
///
/// "Close" is decided from Bluetooth signal strength (RSSI), smoothed so one
/// lucky reading does not count. When a neighbour gets close we send it our
/// card; its card is shown only if it is close by our own measurement too,
/// so a phone across the room cannot push a card onto the screen.
class TouchController extends ChangeNotifier {
  TouchController(this.core, {DateTime Function()? clock}) : _now = clock ?? DateTime.now {
    _subs
      ..add(core.rssi.listen((e) => onRssi(e.$1, e.$2, e.$3)))
      ..add(core.touches.listen(onCard));
  }

  final VerseCore core;
  final DateTime Function() _now;
  final List<StreamSubscription<Object?>> _subs = [];

  /// Smoothed signal at or above this counts as touching. Phones held back
  /// to back read about -25..-40 dBm; at arm's length about -55..-65.
  static const enterDbm = -42.0;

  /// Below this the phones have moved apart (a gap avoids flicker).
  static const exitDbm = -56.0;

  /// Readings in a row at or above [enterDbm] before it counts.
  static const enterSamples = 2;

  /// Our card is sent to the same phone at most this often.
  static const offerEvery = Duration(seconds: 15);

  /// After "Не сейчас", that phone stays quiet this long.
  static const snooze = Duration(seconds: 45);

  /// A card that came before our own reading said "close" is kept this long.
  static const pendingFor = Duration(seconds: 5);

  final Map<String, _Peer> _peers = {};

  TouchPhase phase = TouchPhase.idle;

  /// The card on screen (offer, waiting, done).
  TouchCard? card;

  /// Phone that is close right now, if any.
  String? nearPeer;

  _Peer _peer(String id) => _peers.putIfAbsent(id, _Peer.new);

  /// One RSSI reading of [link] to [peer], in dBm.
  void onRssi(int link, String peer, int dbm) {
    final p = _peer(peer);
    final now = _now();
    // Old readings say nothing about now.
    if (p.at == null || now.difference(p.at!) > const Duration(seconds: 3)) {
      p.level = dbm.toDouble();
      p.streak = 0;
    } else {
      p.level = p.level * 0.5 + dbm * 0.5;
    }
    p.at = now;
    p.link = link;
    p.streak = p.level >= enterDbm ? p.streak + 1 : 0;

    if (!p.close && p.streak >= enterSamples) {
      p.close = true;
      _becameClose(peer, p, now);
    } else if (p.close && p.level < exitDbm) {
      p.close = false;
      if (nearPeer == peer) {
        nearPeer = null;
        if (phase == TouchPhase.near) phase = TouchPhase.idle;
        notifyListeners();
      }
    }
  }

  void _becameClose(String peer, _Peer p, DateTime now) {
    if (_snoozed(p, now)) return;
    if (card != null && card!.peer != peer) return; // busy with someone else
    nearPeer = peer;
    if (phase == TouchPhase.idle) phase = TouchPhase.near;
    _offer(p, now);
    final pending = p.pending;
    if (pending != null && now.difference(p.pendingAt!) < pendingFor) {
      p.pending = null;
      _show(pending);
    }
    notifyListeners();
  }

  void _offer(_Peer p, DateTime now, {bool accept = false}) {
    if (!accept && p.offeredAt != null && now.difference(p.offeredAt!) < offerEvery) return;
    final link = p.link;
    if (link == null) return;
    try {
      core.touchOffer(link, accept: accept);
      p.offeredAt = now;
    } on VerseException catch (e) {
      debugPrint('touch offer: ${e.message}');
    }
  }

  /// A card came from a phone.
  void onCard(TouchCard c) {
    final p = _peer(c.peer);
    final now = _now();
    p.link = c.link;
    if (_snoozed(p, now)) return;
    final shown = card?.peer == c.peer;
    if (!p.close && !shown) {
      // Not close by our reading (yet): keep it a moment.
      p.pending = c;
      p.pendingAt = now;
      return;
    }
    if (!shown && card != null) return; // busy with someone else
    _offer(p, now);
    _show(c);
    notifyListeners();
  }

  void _show(TouchCard c) {
    final mine = phase == TouchPhase.waiting && card?.peer == c.peer;
    card = c;
    if (mine && c.accept) {
      phase = TouchPhase.done;
      _finishLater();
    } else if (phase != TouchPhase.waiting && phase != TouchPhase.done) {
      phase = TouchPhase.offer;
    }
  }

  /// "Обменяться": add them and tell them.
  void accept() {
    final c = card;
    if (c == null) return;
    try {
      core.touchAccept(c.peer);
    } on VerseException catch (e) {
      debugPrint('touch accept: ${e.message}');
      return;
    }
    _peer(c.peer).offeredAt = _now();
    if (c.accept) {
      phase = TouchPhase.done;
      _finishLater();
    } else {
      phase = TouchPhase.waiting;
    }
    notifyListeners();
  }

  /// "Не сейчас", or close after the exchange.
  void dismiss() {
    final c = card;
    if (c != null && phase != TouchPhase.done) _peer(c.peer).snoozedAt = _now();
    _finish?.cancel();
    card = null;
    nearPeer = null;
    phase = TouchPhase.idle;
    notifyListeners();
  }

  Timer? _finish;

  void _finishLater() {
    _finish?.cancel();
    _finish = Timer(const Duration(milliseconds: 2600), () {
      card = null;
      phase = TouchPhase.idle;
      notifyListeners();
    });
  }

  bool _snoozed(_Peer p, DateTime now) =>
      p.snoozedAt != null && now.difference(p.snoozedAt!) < snooze;

  @override
  void dispose() {
    _finish?.cancel();
    for (final s in _subs) {
      s.cancel();
    }
    super.dispose();
  }
}

class _Peer {
  double level = -100;
  int streak = 0;
  DateTime? at;
  int? link;
  bool close = false;
  DateTime? offeredAt;
  DateTime? snoozedAt;
  TouchCard? pending;
  DateTime? pendingAt;
}
