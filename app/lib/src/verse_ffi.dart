// Raw bindings to the Rust core. Use [VerseCore] instead of these directly.
@DefaultAsset('package:verse_app/src/verse_ffi.dart')
library;

import 'dart:ffi';

import 'package:ffi/ffi.dart';

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Pointer<Utf8>, Pointer<Pointer<Utf8>>)>(
    symbol: 'verse_open')
external Pointer<Utf8> _verseOpen(
    Pointer<Utf8> path, Pointer<Utf8> keyHex, Pointer<Pointer<Utf8>> err);

@Native<Pointer<Utf8> Function(Pointer<Utf8>, Pointer<Utf8>)>(symbol: 'verse_call')
external Pointer<Utf8> _verseCall(Pointer<Utf8> handle, Pointer<Utf8> request);

@Native<Void Function(Pointer<Utf8>)>(symbol: 'verse_free')
external void _verseFree(Pointer<Utf8> s);

@Native<Void Function(Pointer<Utf8>)>(symbol: 'verse_close')
external void _verseClose(Pointer<Utf8> handle);

/// Thin, synchronous wrapper over the four C functions.
class VerseFfi {
  VerseFfi._(this._handle);

  final Pointer<Utf8> _handle;
  bool _closed = false;

  /// Opens the encrypted database at [path] with a 64-char hex [keyHex].
  static VerseFfi open(String path, String keyHex) {
    final p = path.toNativeUtf8();
    final k = keyHex.toNativeUtf8();
    final err = calloc<Pointer<Utf8>>();
    try {
      final h = _verseOpen(p, k, err);
      if (h == nullptr) {
        final msg = err.value == nullptr ? 'unknown error' : err.value.toDartString();
        if (err.value != nullptr) _verseFree(err.value);
        throw StateError('Cannot open Verse database: $msg');
      }
      return VerseFfi._(h);
    } finally {
      calloc.free(p);
      calloc.free(k);
      calloc.free(err);
    }
  }

  /// Sends one JSON request, returns the JSON reply.
  String call(String requestJson) {
    if (_closed) throw StateError('closed');
    final r = requestJson.toNativeUtf8();
    try {
      final out = _verseCall(_handle, r);
      try {
        return out.toDartString();
      } finally {
        _verseFree(out);
      }
    } finally {
      calloc.free(r);
    }
  }

  void close() {
    if (_closed) return;
    _closed = true;
    _verseClose(_handle);
  }
}
