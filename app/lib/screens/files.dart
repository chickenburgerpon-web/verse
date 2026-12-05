import 'dart:io';

import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';
import 'package:open_filex/open_filex.dart';

import '../src/attach.dart';
import '../src/core.dart';
import '../src/models.dart';
import 'common.dart';

/// Ask what to attach, then send every picked file. [onSent] runs after
/// each one so the chat can show it.
Future<void> attachAndSend(
  BuildContext context,
  VerseCore core, {
  String? peer,
  String? group,
  required VoidCallback onSent,
}) async {
  final media = await showModalBottomSheet<bool>(
    context: context,
    builder: (ctx) => SafeArea(
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          ListTile(
            leading: const Icon(Icons.photo_library_outlined),
            title: const Text('Фото или видео'),
            onTap: () => Navigator.pop(ctx, true),
          ),
          ListTile(
            leading: const Icon(Icons.insert_drive_file_outlined),
            title: const Text('Файл'),
            onTap: () => Navigator.pop(ctx, false),
          ),
        ],
      ),
    ),
  );
  if (media == null) return;
  final List<PickedFile> files;
  try {
    files = await pickFiles(media: media);
  } catch (e) {
    if (context.mounted) showError(context, e);
    return;
  }
  for (final f in files) {
    try {
      await sendPicked(core, f, peer: peer, group: group);
      onSent();
    } catch (e) {
      if (context.mounted) showError(context, e);
    }
  }
}

/// The file part of a chat bubble: a picture, a video tile or a document row.
class FileContent extends StatelessWidget {
  const FileContent(this.m, {super.key, required this.fg});
  final ChatMessage m;
  final Color fg;

  @override
  Widget build(BuildContext context) {
    final f = m.file!;
    final ready = f.state == FileState.complete && (m.outgoing || f.done >= f.total);
    final failed = f.state == FileState.failed;
    final moving = !failed && f.done < f.total;
    Widget body;
    if (f.isImage || f.isVideo) {
      final Widget picture;
      if (f.isImage && ready) {
        picture = Image.file(
          File(f.path),
          fit: BoxFit.cover,
          cacheWidth: 600,
          errorBuilder: (_, _, _) => _thumbOrBox(f),
        );
      } else {
        picture = _thumbOrBox(f);
      }
      body = ClipRRect(
        borderRadius: BorderRadius.circular(12),
        child: ConstrainedBox(
          constraints: const BoxConstraints(
            maxWidth: 260,
            maxHeight: 320,
            minWidth: 160,
            minHeight: 120,
          ),
          child: Stack(
            alignment: Alignment.center,
            children: [
              picture,
              if (f.isVideo && ready)
                const CircleAvatar(
                  radius: 24,
                  backgroundColor: Colors.black54,
                  child: Icon(Icons.play_arrow, color: Colors.white, size: 32),
                ),
              if (moving || failed) _ProgressBadge(f),
            ],
          ),
        ),
      );
    } else {
      body = Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          SizedBox(
            width: 44,
            height: 44,
            child: Stack(
              alignment: Alignment.center,
              children: [
                if (moving) CircularProgressIndicator(value: f.progress, color: fg, strokeWidth: 3),
                Icon(failed ? Icons.error_outline : Icons.insert_drive_file_outlined, color: fg),
              ],
            ),
          ),
          const SizedBox(width: 8),
          Flexible(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  f.name,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: fg, fontWeight: FontWeight.w700),
                ),
                Text(
                  _subtitle(f, m.outgoing),
                  style: TextStyle(color: fg.withValues(alpha: 0.7), fontSize: 13),
                ),
              ],
            ),
          ),
        ],
      );
    }
    return GestureDetector(
      onTap: ready ? () => _open(context, f) : null,
      onLongPress: () => _actions(context, f, ready),
      child: body,
    );
  }

  Widget _thumbOrBox(FileInfo f) {
    if (f.thumb != null) {
      return Image.memory(f.thumb!, fit: BoxFit.cover, gaplessPlayback: true);
    }
    return Container(
      width: 220,
      height: 160,
      color: Colors.black,
      alignment: Alignment.center,
      child: Icon(
        f.isVideo ? Icons.movie_outlined : Icons.image_outlined,
        color: Colors.white54,
        size: 40,
      ),
    );
  }

  void _open(BuildContext context, FileInfo f) {
    if (f.isImage) {
      Navigator.push(context, MaterialPageRoute(builder: (_) => ImageViewer(file: f)));
    } else {
      openExternally(context, f);
    }
  }

  void _actions(BuildContext context, FileInfo f, bool ready) {
    showModalBottomSheet<void>(
      context: context,
      builder: (ctx) => SafeArea(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ListTile(
              title: Text(f.name, maxLines: 1, overflow: TextOverflow.ellipsis),
              subtitle: Text(_subtitle(f, m.outgoing)),
            ),
            if (ready) ...[
              ListTile(
                leading: const Icon(Icons.open_in_new),
                title: const Text('Открыть в другом приложении'),
                onTap: () {
                  Navigator.pop(ctx);
                  openExternally(context, f);
                },
              ),
              ListTile(
                leading: const Icon(Icons.download_outlined),
                title: const Text('Сохранить как…'),
                onTap: () {
                  Navigator.pop(ctx);
                  saveAs(context, f);
                },
              ),
            ],
          ],
        ),
      ),
    );
  }
}

String _subtitle(FileInfo f, bool outgoing) {
  final size = humanSize(f.size);
  if (f.state == FileState.failed) return '$size · не удалось';
  if (f.done < f.total) {
    final pct = (f.progress * 100).floor();
    return '$size · ${outgoing ? 'отправлено' : 'загружено'} $pct%';
  }
  return size;
}

class _ProgressBadge extends StatelessWidget {
  const _ProgressBadge(this.f);
  final FileInfo f;

  @override
  Widget build(BuildContext context) {
    final failed = f.state == FileState.failed;
    return Container(
      padding: const EdgeInsets.all(10),
      decoration: const BoxDecoration(color: Colors.black54, shape: BoxShape.circle),
      child: SizedBox(
        width: 36,
        height: 36,
        child: failed
            ? const Icon(Icons.error_outline, color: Colors.white)
            : CircularProgressIndicator(value: f.progress, color: Colors.white, strokeWidth: 3),
      ),
    );
  }
}

/// A picture on the whole screen, with zoom.
class ImageViewer extends StatelessWidget {
  const ImageViewer({super.key, required this.file});
  final FileInfo file;

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      backgroundColor: Colors.black,
      appBar: AppBar(
        backgroundColor: Colors.black,
        foregroundColor: Colors.white,
        title: Text(file.name, overflow: TextOverflow.ellipsis),
        actions: [
          IconButton(
            tooltip: 'Открыть в другом приложении',
            icon: const Icon(Icons.open_in_new),
            onPressed: () => openExternally(context, file),
          ),
          IconButton(
            tooltip: 'Сохранить как…',
            icon: const Icon(Icons.download_outlined),
            onPressed: () => saveAs(context, file),
          ),
        ],
      ),
      body: InteractiveViewer(maxScale: 8, child: Center(child: Image.file(File(file.path)))),
    );
  }
}

Future<void> openExternally(BuildContext context, FileInfo f) async {
  String? problem;
  if (Platform.isAndroid || Platform.isIOS) {
    final r = await OpenFilex.open(
      f.path,
      type: f.mime == 'application/octet-stream' ? null : f.mime,
    );
    if (r.type != ResultType.done) problem = r.message;
  } else {
    // Desktop: let the system open it with the default app.
    final r = Platform.isWindows
        ? await Process.run('explorer', [f.path])
        : await Process.run(Platform.isMacOS ? 'open' : 'xdg-open', [f.path]);
    // explorer returns 1 even on success.
    if (!Platform.isWindows && r.exitCode != 0) problem = '${r.stderr}';
  }
  if (problem != null && context.mounted) {
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text('Нечем открыть этот файл ($problem)')));
  }
}

Future<void> saveAs(BuildContext context, FileInfo f) async {
  final messenger = ScaffoldMessenger.of(context);
  try {
    final out = await FilePicker.saveFile(
      fileName: f.name,
      bytes: await File(f.path).readAsBytes(),
      mimeType: f.mime,
    );
    if (out == null) return;
    messenger.showSnackBar(const SnackBar(content: Text('Сохранено')));
  } catch (e) {
    messenger.showSnackBar(SnackBar(content: Text('Не удалось сохранить: $e')));
  }
}
