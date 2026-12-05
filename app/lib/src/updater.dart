import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';

/// Self-update from GitHub Releases.
///
/// The release workflow (.github/workflows/release.yml) builds the app with
/// `--dart-define=VERSE_BUILD=<n>` and publishes `verse-update.json` next to
/// the APK and the Windows zip. On launch the app reads that file, and when
/// its build is newer it offers to download the package, checks its SHA-256
/// and installs it over the running app. User data lives outside the install
/// folder (and Android keeps it across updates), so it survives.
class Updater {
  /// Build number baked in by the release workflow. 0 means a developer or
  /// CI build: those don't update themselves (Android would refuse anyway,
  /// they are signed with a different key).
  static const currentBuild = int.fromEnvironment('VERSE_BUILD');
  static const currentVersion = String.fromEnvironment(
    'VERSE_VERSION',
    defaultValue: 'dev',
  );

  /// Where to look for the newest release, tried in order. More mirrors can
  /// go here later (a CDN, or a copy passed along over the mesh).
  static const sources = [
    'https://github.com/chickenburgerpon-web/verse/releases/latest/download/verse-update.json',
    'https://api.github.com/repos/chickenburgerpon-web/verse/releases/latest',
  ];

  static const _channel = MethodChannel('verse/update');

  /// The platform key in the manifest's `assets`, or null when this platform
  /// can't update itself (iOS updates only through the App Store / TestFlight).
  static String? get platform {
    if (Platform.isAndroid) return 'android';
    if (Platform.isWindows) return 'windows';
    return null;
  }

  static bool get supported => currentBuild > 0 && platform != null;

  /// Returns the newer release, or null when there is none or nothing could
  /// be reached (no internet, blocked: the app just keeps working).
  static Future<UpdateInfo?> check() async {
    if (!supported) return null;
    for (final url in sources) {
      try {
        final json = await _getJson(url);
        final info = url.contains('api.github.com')
            ? await _fromApiRelease(json)
            : UpdateInfo.fromJson(json);
        if (info == null) continue;
        if (info.build <= currentBuild) return null;
        if (info.assets[platform] == null) return null;
        return info;
      } catch (_) {
        // Try the next source.
      }
    }
    return null;
  }

  /// The API answer has no build numbers; it only tells us where the
  /// manifest of the latest release is.
  static Future<UpdateInfo?> _fromApiRelease(
    Map<String, dynamic> release,
  ) async {
    final assets = (release['assets'] as List).cast<Map<String, dynamic>>();
    final manifest = assets.where((a) => a['name'] == 'verse-update.json');
    if (manifest.isEmpty) return null;
    return UpdateInfo.fromJson(
      await _getJson(manifest.first['browser_download_url'] as String),
    );
  }

  static HttpClient _client() => HttpClient()
    ..connectionTimeout = const Duration(seconds: 10)
    ..userAgent = 'Verse/$currentVersion';

  static Future<Map<String, dynamic>> _getJson(String url) async {
    final client = _client();
    try {
      final req = await client.getUrl(Uri.parse(url));
      final res = await req.close().timeout(const Duration(seconds: 15));
      if (res.statusCode != 200) {
        throw HttpException('HTTP ${res.statusCode}', uri: Uri.parse(url));
      }
      final body = await res.transform(utf8.decoder).join();
      return jsonDecode(body) as Map<String, dynamic>;
    } finally {
      client.close();
    }
  }

  /// Downloads this platform's package and checks its hash. [onProgress]
  /// gets a value from 0 to 1.
  static Future<File> download(
    UpdateInfo info,
    void Function(double) onProgress,
  ) async {
    final asset = info.assets[platform]!;
    final dir = Directory(
      '${(await getTemporaryDirectory()).path}/verse-update',
    );
    await dir.create(recursive: true);
    final file = File('${dir.path}/${asset.fileName}');
    final client = _client();
    try {
      final req = await client.getUrl(Uri.parse(asset.url));
      final res = await req.close();
      if (res.statusCode != 200) throw 'Сервер ответил ${res.statusCode}';
      final total = asset.size > 0 ? asset.size : res.contentLength;
      final sink = file.openWrite();
      final hashOut = _DigestSink();
      final hasher = sha256.startChunkedConversion(hashOut);
      var got = 0;
      await for (final chunk in res.timeout(const Duration(seconds: 30))) {
        sink.add(chunk);
        hasher.add(chunk);
        got += chunk.length;
        if (total > 0) onProgress(got / total);
      }
      await sink.close();
      hasher.close();
      if (hashOut.value.toString() != asset.sha256.toLowerCase()) {
        await file.delete();
        throw 'Файл обновления повреждён (не совпала контрольная сумма). Попробуйте ещё раз.';
      }
      return file;
    } finally {
      client.close();
    }
  }

  /// Installs the downloaded package. On Android the system shows its own
  /// "Update this app?" screen; the first time it also asks to allow
  /// installs from Verse. On Windows the app closes, a small script swaps
  /// the files and starts the new version.
  ///
  /// Returns a message for the user when they still need to do something.
  static Future<String?> install(File file) async {
    if (Platform.isAndroid) {
      final r = await _channel.invokeMethod<String>('install', {
        'path': file.path,
      });
      if (r == 'need_permission') {
        return 'Разрешите Verse устанавливать обновления в открывшихся настройках, '
            'вернитесь и нажмите «Обновить» ещё раз.';
      }
      return null;
    }
    if (Platform.isWindows) {
      await _installWindows(file);
      return null;
    }
    throw UnsupportedError('Self-update is not supported here');
  }

  static Future<void> _installWindows(File zip) async {
    final exe = Platform.resolvedExecutable;
    final appDir = File(exe).parent.path;
    final script = File('${zip.parent.path}\\apply-update.ps1');
    // Waits for this process to exit, unpacks the new files over the old
    // ones (the database lives in AppData, not here) and starts Verse again.
    // PowerShell 5 reads a script without a BOM in the ANSI code page, which
    // breaks Cyrillic text and paths.
    await script.writeAsBytes([
      0xEF,
      0xBB,
      0xBF,
      ...utf8.encode('''
\$ErrorActionPreference = 'Stop'
try { Wait-Process -Id $pid -Timeout 60 } catch {}
Start-Sleep -Milliseconds 500
try {
  Expand-Archive -LiteralPath '${_ps(zip.path)}' -DestinationPath '${_ps(appDir)}' -Force
} catch {
  Add-Type -AssemblyName PresentationFramework
  [System.Windows.MessageBox]::Show("Не удалось обновить Verse: \$_", 'Verse') | Out-Null
}
Start-Process -FilePath '${_ps(exe)}'
'''),
    ]);
    await Process.start('powershell.exe', [
      '-NoProfile',
      '-ExecutionPolicy',
      'Bypass',
      '-WindowStyle',
      'Hidden',
      '-File',
      script.path,
    ], mode: ProcessStartMode.detached);
    exit(0);
  }

  static String _ps(String s) => s.replaceAll("'", "''");
}

class _DigestSink implements Sink<Digest> {
  late Digest value;
  @override
  void add(Digest data) => value = data;
  @override
  void close() {}
}

class UpdateAsset {
  UpdateAsset({required this.url, required this.sha256, required this.size});
  final String url;
  final String sha256;
  final int size;

  String get fileName => Uri.parse(url).pathSegments.last;

  factory UpdateAsset.fromJson(Map<String, dynamic> j) => UpdateAsset(
    url: j['url'] as String,
    sha256: j['sha256'] as String,
    size: (j['size'] as num?)?.toInt() ?? 0,
  );
}

class UpdateInfo {
  UpdateInfo({
    required this.version,
    required this.build,
    required this.minBuild,
    required this.notes,
    required this.assets,
  });

  final String version;
  final int build;

  /// Builds below this must update before they can be used.
  final int minBuild;
  final String notes;
  final Map<String, UpdateAsset> assets;

  bool get mandatory => Updater.currentBuild < minBuild;

  factory UpdateInfo.fromJson(Map<String, dynamic> j) => UpdateInfo(
    version: j['version'] as String,
    build: (j['build'] as num).toInt(),
    minBuild: (j['min_build'] as num?)?.toInt() ?? 0,
    notes: (j['notes'] as String?) ?? '',
    assets: {
      for (final e in ((j['assets'] as Map?) ?? {}).entries)
        e.key as String: UpdateAsset.fromJson(
          (e.value as Map).cast<String, dynamic>(),
        ),
    },
  );
}
