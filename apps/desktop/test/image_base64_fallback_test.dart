import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

void main() {
  group('ZiImageMediaCodec.maybeDecodeBase64Image', () {
    final png = Uint8List.fromList([
      0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, //
      0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, //
      ...List.filled(64, 0xAB),
    ]);

    test('decodes legacy base64-text image artifacts back to raw bytes', () {
      final asText = Uint8List.fromList(utf8.encode(base64Encode(png)));
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(asText), png);
    });

    test('leaves raw image bytes untouched', () {
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(png), png);
    });

    test('leaves plain text and base64-of-text untouched', () {
      final text = Uint8List.fromList(utf8.encode('hello 世界，这不是图片'));
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(text), text);
      final b64Text = Uint8List.fromList(utf8.encode(base64Encode(text)));
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(b64Text), b64Text);
      expect(ZiImageMediaCodec.maybeDecodeBase64Image(Uint8List(0)), isEmpty);
    });
  });
}
