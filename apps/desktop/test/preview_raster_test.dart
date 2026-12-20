import 'dart:convert';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/widgets/preview_raster.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiImageMediaCodec;

Future<Uint8List> _png(int width, int height) async {
  final recorder = ui.PictureRecorder();
  ui.Canvas(recorder).drawColor(const ui.Color(0xff336699), ui.BlendMode.src);
  final picture = recorder.endRecording();
  final image = await picture.toImage(width, height);
  picture.dispose();
  try {
    final data = await image.toByteData(format: ui.ImageByteFormat.png);
    return data!.buffer.asUint8List();
  } finally {
    image.dispose();
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('tall preview fits both axes and quantizes resize targets', () async {
    final bytes = await _png(16, 8192);
    final raster = await ZiPreviewRaster.read(bytes);
    expect(raster.bytes, same(bytes));
    expect((raster.width, raster.height), (16, 8192));
    final target = raster.cacheSize(const ui.Size(1920, 200), 1);
    expect(target, (width: 1, height: 512));
    expect(raster.cacheSize(const ui.Size(1920, 240), 1), target);
    expect(raster.cacheSize(const ui.Size(1920, 240), 2), (
      width: 2,
      height: 1024,
    ));
    expect(raster.cacheSize(const ui.Size(4096, 4096), 2), (
      width: 8,
      height: 4096,
    ));

    final codec = await ui.instantiateImageCodec(
      raster.bytes,
      targetWidth: target.width,
      targetHeight: target.height,
    );
    addTearDown(codec.dispose);
    final frame = await codec.getNextFrame();
    addTearDown(frame.image.dispose);
    expect((frame.image.width, frame.image.height), (1, 512));
  });

  test('non-images survive legacy image detection unchanged', () {
    final text = utf8.encode('hello 世界，这不是图片');
    for (final input in [text, utf8.encode(base64Encode(text)), Uint8List(0)]) {
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(input), input);
    }
  });

  test('small legacy base64 preview keeps native dimensions', () async {
    final bytes = await _png(32, 16);
    final encoded = Uint8List.fromList(utf8.encode(base64Encode(bytes)));
    expect(ZiImageMediaCodec.maybeDecodeBase64Image(bytes), bytes);
    expect(ZiImageMediaCodec.maybeDecodeBase64Image(encoded), bytes);
    final raster = await ZiPreviewRaster.read(encoded);
    expect(raster.bytes, bytes);
    expect(raster.cacheSize(const ui.Size(1920, 1080), 2), (
      width: 32,
      height: 16,
    ));
  });
}
