import 'package:flutter_test/flutter_test.dart';
import 'package:verse_app/src/updater.dart';

void main() {
  test('reads the release manifest', () {
    final info = UpdateInfo.fromJson({
      'version': '0.2.0',
      'build': 2000,
      'min_build': 2000,
      'notes': 'Звонки',
      'assets': {
        'android': {
          'url': 'https://github.com/o/r/releases/download/v0.2.0/verse-android.apk',
          'sha256': 'ab',
          'size': 10,
        },
      },
    });
    expect(info.version, '0.2.0');
    expect(info.build, 2000);
    expect(info.assets['android']!.fileName, 'verse-android.apk');
    // Dev builds (VERSE_BUILD unset) are below any min_build.
    expect(info.mandatory, isTrue);
    expect(Updater.supported, isFalse);
  });
}
