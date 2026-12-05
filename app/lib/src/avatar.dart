import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:image/image.dart' as img;
import 'package:image_picker/image_picker.dart';

/// Largest picture the core accepts (see MAX_AVATAR in verse-node).
const maxAvatarBytes = 10 * 1024;

/// Let the user pick a photo and turn it into a small square JPEG that fits
/// in one message. Null if they cancelled.
Future<Uint8List?> pickAvatar() async {
  final file = await ImagePicker().pickImage(
    source: ImageSource.gallery,
    maxWidth: 640,
    maxHeight: 640,
  );
  if (file == null) return null;
  return compute(shrinkAvatar, await file.readAsBytes());
}

/// Crop to a square in the middle, scale down and compress until it fits.
Uint8List shrinkAvatar(Uint8List bytes) {
  final src = img.decodeImage(bytes);
  if (src == null) throw const FormatException('Это не картинка');
  final side = min(src.width, src.height);
  final square = img.copyCrop(
    src,
    x: (src.width - side) ~/ 2,
    y: (src.height - side) ~/ 2,
    width: side,
    height: side,
  );
  for (final size in [160, 120, 96]) {
    final small = img.copyResize(
      square,
      width: size,
      height: size,
      interpolation: img.Interpolation.average,
    );
    for (var q = 85; q >= 45; q -= 10) {
      final out = img.encodeJpg(small, quality: q);
      if (out.length <= maxAvatarBytes) return out;
    }
  }
  throw const FormatException('Не удалось уменьшить картинку');
}
