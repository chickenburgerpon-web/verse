import 'dart:io';
import 'dart:math';

import 'package:file_picker/file_picker.dart';
import 'package:flutter/foundation.dart';
import 'package:image/image.dart' as img;
import 'package:path_provider/path_provider.dart';

import 'core.dart';

/// Largest file the core sends (MAX_FILE in verse-node).
const maxFileBytes = 200 * 1024 * 1024;

/// Largest preview picture (MAX_THUMB in verse-node).
const maxThumbBytes = 10 * 1024;

/// A file the user picked, still where the system put it.
class PickedFile {
  PickedFile({required this.path, required this.name, required this.size});
  final String path;
  final String name;
  final int size;
  String get mime => mimeOf(name);
}

/// Let the user pick photos and videos ([media]) or any files.
Future<List<PickedFile>> pickFiles({required bool media}) async {
  final r = await FilePicker.pickFiles(type: media ? FileType.media : FileType.any);
  return [
    for (final f in r)
      if (f.path != null)
        PickedFile(path: f.path!, name: f.name, size: await File(f.path!).length()),
  ];
}

const _mimes = {
  'jpg': 'image/jpeg',
  'jpeg': 'image/jpeg',
  'png': 'image/png',
  'gif': 'image/gif',
  'webp': 'image/webp',
  'heic': 'image/heic',
  'heif': 'image/heif',
  'bmp': 'image/bmp',
  'mp4': 'video/mp4',
  'm4v': 'video/mp4',
  'mov': 'video/quicktime',
  'webm': 'video/webm',
  'mkv': 'video/x-matroska',
  '3gp': 'video/3gpp',
  'avi': 'video/x-msvideo',
  'mp3': 'audio/mpeg',
  'm4a': 'audio/mp4',
  'ogg': 'audio/ogg',
  'wav': 'audio/wav',
  'pdf': 'application/pdf',
  'txt': 'text/plain',
  'zip': 'application/zip',
  'apk': 'application/vnd.android.package-archive',
  'doc': 'application/msword',
  'docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  'xls': 'application/vnd.ms-excel',
  'xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  'ppt': 'application/vnd.ms-powerpoint',
  'pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
};

String mimeOf(String name) {
  final dot = name.lastIndexOf('.');
  if (dot < 0) return 'application/octet-stream';
  return _mimes[name.substring(dot + 1).toLowerCase()] ?? 'application/octet-stream';
}

/// Small JPEG preview of a picture, so the other side sees it before the
/// whole file has arrived. Null for anything that is not a picture we can
/// decode.
Future<Uint8List?> makeThumb(String path, String mime) async {
  if (!mime.startsWith('image/')) return null;
  final file = File(path);
  if (await file.length() > 40 * 1024 * 1024) return null;
  try {
    return await compute(shrinkThumb, await file.readAsBytes());
  } catch (_) {
    return null;
  }
}

Uint8List? shrinkThumb(Uint8List bytes) {
  final src = img.decodeImage(bytes);
  if (src == null) return null;
  final oriented = img.bakeOrientation(src);
  for (final side in [320, 240, 160, 96]) {
    final scale = side / max(oriented.width, oriented.height);
    final small = scale >= 1
        ? oriented
        : img.copyResize(
            oriented,
            width: (oriented.width * scale).round(),
            height: (oriented.height * scale).round(),
            interpolation: img.Interpolation.average,
          );
    for (var q = 70; q >= 30; q -= 10) {
      final out = img.encodeJpg(small, quality: q);
      if (out.length <= maxThumbBytes) return out;
    }
  }
  return null;
}

/// Copy a picked file next to the core's database (without blocking the
/// screen) and hand it to the core, which moves it into its own folder and
/// sends it. Returns the new message id.
Future<int> sendPicked(VerseCore core, PickedFile f, {String? peer, String? group}) async {
  if (f.size > maxFileBytes) {
    throw const FileTooBig();
  }
  final base = await getApplicationSupportDirectory();
  final outbox = Directory('${base.path}/verse-files/outbox');
  await outbox.create(recursive: true);
  final tmp = '${outbox.path}/${DateTime.now().microsecondsSinceEpoch}';
  await File(f.path).copy(tmp);
  final thumb = await makeThumb(tmp, f.mime);
  try {
    return core.sendFile(
      peer: peer,
      group: group,
      path: tmp,
      name: f.name,
      mime: f.mime,
      thumb: thumb,
    );
  } catch (_) {
    await File(tmp).delete().catchError((_) => File(tmp));
    rethrow;
  }
}

class FileTooBig implements Exception {
  const FileTooBig();
  @override
  String toString() => 'Файл больше 200 МБ: такой пока не отправить.';
}

/// 1,5 МБ
String humanSize(int bytes) {
  if (bytes < 1024) return '$bytes Б';
  if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(0)} КБ';
  if (bytes < 1024 * 1024 * 1024) {
    return '${(bytes / 1024 / 1024).toStringAsFixed(1).replaceAll('.', ',')} МБ';
  }
  return '${(bytes / 1024 / 1024 / 1024).toStringAsFixed(1).replaceAll('.', ',')} ГБ';
}
