// Builds the Rust core (crates/verse-ffi) for the platform being built and
// bundles it into the app. Needs rustup on the build machine.
import 'package:hooks/hooks.dart';
import 'package:native_toolchain_rust/native_toolchain_rust.dart';

void main(List<String> args) async {
  await build(args, (input, output) async {
    await RustBuilder(
      assetName: 'src/verse_ffi.dart',
      cratePath: '../crates/verse-ffi',
    ).run(input: input, output: output);
  });
}
