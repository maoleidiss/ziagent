import 'dart:convert';
import 'dart:typed_data';

/// 零依赖 DOCX 写入器：把预览提取出的 Markdown 正文重新生成为标准 Word 文档。
///
/// 只用 ZIP STORE（不压缩，Word 同样接受）+ 手工 CRC32，避免为单个功能引入新依赖。
/// 保留标题层级、列表、粗体/代码行内样式与表格；图片与复杂样式在正文提取阶段即已丢失，属预期简化。

int ziCrc32(List<int> data) {
  var crc = 0xFFFFFFFF;
  for (final b in data) {
    crc ^= b & 0xFF;
    for (var i = 0; i < 8; i++) {
      crc = (crc & 1) != 0 ? (crc >> 1) ^ 0xEDB88320 : crc >> 1;
    }
  }
  return crc ^ 0xFFFFFFFF;
}

void _u16(BytesBuilder out, int v) {
  final b = ByteData(2)..setUint16(0, v & 0xFFFF, Endian.little);
  out.add(b.buffer.asUint8List());
}

void _u32(BytesBuilder out, int v) {
  final b = ByteData(4)..setUint32(0, v & 0xFFFFFFFF, Endian.little);
  out.add(b.buffer.asUint8List());
}

/// ZIP STORE 打包（文件名 UTF-8，固定日期 2024-01-01）。
Uint8List ziZipStore(Map<String, Uint8List> entries) {
  final out = BytesBuilder();
  final central = BytesBuilder();
  const modTime = 0;
  const modDate = ((2024 - 1980) << 9) | (1 << 5) | 1;
  for (final e in entries.entries) {
    final name = utf8.encode(e.key);
    final data = e.value;
    final crc = ziCrc32(data);
    final localOffset = out.length;
    _u32(out, 0x04034B50);
    _u16(out, 20);
    _u16(out, 0x0800);
    _u16(out, 0);
    _u16(out, modTime);
    _u16(out, modDate);
    _u32(out, crc);
    _u32(out, data.length);
    _u32(out, data.length);
    _u16(out, name.length);
    _u16(out, 0);
    out.add(name);
    out.add(data);

    _u32(central, 0x02014B50);
    _u16(central, 20);
    _u16(central, 20);
    _u16(central, 0x0800);
    _u16(central, 0);
    _u16(central, modTime);
    _u16(central, modDate);
    _u32(central, crc);
    _u32(central, data.length);
    _u32(central, data.length);
    _u16(central, name.length);
    _u16(central, 0);
    _u16(central, 0);
    _u16(central, 0);
    _u16(central, 0);
    _u32(central, 0);
    _u32(central, localOffset);
    central.add(name);
  }
  final centralBytes = central.toBytes();
  final centralOffset = out.length;
  out.add(centralBytes);
  _u32(out, 0x06054B50);
  _u16(out, 0);
  _u16(out, 0);
  _u16(out, entries.length);
  _u16(out, entries.length);
  _u32(out, centralBytes.length);
  _u32(out, centralOffset);
  _u16(out, 0);
  return out.toBytes();
}

String _xmlEsc(String s) => s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

/// 行内样式：**粗体**、`代码`、[链接文字](url) 只留文字，其余纯文本。
String _runsXml(String text) {
  final out = StringBuffer();

  void emit(String plain, {bool bold = false, bool code = false}) {
    if (plain.isEmpty) return;
    final rprParts = <String>[];
    if (bold) rprParts.add('<w:b/>');
    if (code) rprParts.add('<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas"/>');
    final rpr = rprParts.isEmpty ? '' : '<w:rPr>${rprParts.join()}</w:rPr>';
    out.write('<w:r>$rpr<w:t xml:space="preserve">${_xmlEsc(plain)}</w:t></w:r>');
  }

  var i = 0;
  while (i < text.length) {
    final boldAt = text.indexOf('**', i);
    final codeAt = text.indexOf('`', i);
    final linkAt = text.indexOf('[', i);
    var next = text.length;
    var kind = 0; // 1 bold 2 code 3 link
    if (boldAt >= 0 && boldAt < next) { next = boldAt; kind = 1; }
    if (codeAt >= 0 && codeAt < next) { next = codeAt; kind = 2; }
    if (linkAt >= 0 && linkAt < next) { next = linkAt; kind = 3; }
    if (kind == 0) {
      emit(text.substring(i));
      break;
    }
    if (next > i) emit(text.substring(i, next));
    if (kind == 1) {
      final end = text.indexOf('**', next + 2);
      if (end < 0) {
        emit(text.substring(next));
        break;
      }
      emit(text.substring(next + 2, end), bold: true);
      i = end + 2;
    } else if (kind == 2) {
      final end = text.indexOf('`', next + 1);
      if (end < 0) {
        emit(text.substring(next));
        break;
      }
      emit(text.substring(next + 1, end), code: true);
      i = end + 1;
    } else {
      final close = text.indexOf(']', next + 1);
      final parenEnd = (close >= 0 && close + 1 < text.length && text[close + 1] == '(') ? text.indexOf(')', close + 2) : -1;
      if (parenEnd < 0) {
        emit(text.substring(next, next + 1));
        i = next + 1;
      } else {
        emit(text.substring(next + 1, close));
        i = parenEnd + 1;
      }
    }
  }
  return out.toString();
}

String _paraXml(String text, {String? style, int indentTwips = 0, bool keepNext = false}) {
  final ppr = StringBuffer();
  if (style != null || indentTwips > 0 || keepNext) {
    ppr.write('<w:pPr>');
    if (style != null) ppr.write('<w:pStyle w:val="$style"/>');
    if (keepNext) ppr.write('<w:keepNext/>');
    if (indentTwips > 0) ppr.write('<w:ind w:left="$indentTwips" w:hanging="240"/>');
    ppr.write('</w:pPr>');
  }
  return '<w:p>$ppr${_runsXml(text)}</w:p>';
}

List<String> _tableCells(String line) =>
    line.trim().split('|').map((s) => s.trim()).skip(1).toList().let((l) => l.isNotEmpty && line.trim().endsWith('|') ? l.sublist(0, l.length - (l.last.isEmpty ? 1 : 0)) : l);

extension<T> on List<T> {
  R let<R>(R Function(List<T>) f) => f(this);
}

bool _isTableSeparator(String line) {
  final t = line.trim();
  return t.startsWith('|') && t.contains('-') && RegExp(r'^[\|\-\s:]+$').hasMatch(t);
}

/// Markdown 正文 -> word/document.xml 的 body 内容。
String ziDocxBodyXml(String markdown) {
  final lines = markdown.replaceAll('\r\n', '\n').split('\n');
  final out = StringBuffer();
  final headingRe = RegExp(r'^(#{1,6})\s+(.*)$');
  final bulletRe = RegExp(r'^\s*[-*+]\s+(.*)$');
  final numberedRe = RegExp(r'^\s*\d+[.)]\s+(.*)$');
  var i = 0;
  while (i < lines.length) {
    final line = lines[i];
    final trimmed = line.trim();
    if (trimmed.isEmpty) {
      out.write('<w:p/>');
      i++;
      continue;
    }
    // 表格块：连续管道行（跳过分隔行）
    if (trimmed.startsWith('|') && trimmed.endsWith('|') && trimmed.split('|').length >= 3) {
      final rows = <List<String>>[];
      while (i < lines.length) {
        final t = lines[i].trim();
        if (!t.startsWith('|') || !t.endsWith('|')) break;
        if (_isTableSeparator(t)) {
          i++;
          continue;
        }
        rows.add(_tableCells(t));
        i++;
      }
      if (rows.isNotEmpty) {
        final cols = rows.map((r) => r.length).reduce((a, b) => a > b ? a : b);
        final borders = <String>['top', 'left', 'bottom', 'right', 'insideH', 'insideV']
            .map((b) => '<w:$b w:val="single" w:sz="6" w:space="0" w:color="BFBFBF"/>')
            .join();
        out.write('<w:tbl><w:tblPr><w:tblBorders>$borders</w:tblBorders></w:tblPr>');
        for (var r = 0; r < rows.length; r++) {
          out.write('<w:tr>');
          for (var c = 0; c < cols; c++) {
            final cell = c < rows[r].length ? rows[r][c] : '';
            final text = r == 0 && cell.isNotEmpty ? '**$cell**' : cell;
            out.write('<w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr>${_paraXml(text)}</w:tc>');
          }
          out.write('</w:tr>');
        }
        out.write('</w:tbl>');
      }
      continue;
    }
    final hm = headingRe.firstMatch(line);
    if (hm != null) {
      final level = hm.group(1)!.length.clamp(1, 3);
      out.write(_paraXml(hm.group(2)!, style: 'Heading$level', keepNext: true));
      i++;
      continue;
    }
    final bm = bulletRe.firstMatch(line);
    if (bm != null) {
      out.write(_paraXml('• ${bm.group(1)!}', indentTwips: 420));
      i++;
      continue;
    }
    final nm = numberedRe.firstMatch(line);
    if (nm != null) {
      out.write(_paraXml(line.trim(), indentTwips: 420));
      i++;
      continue;
    }
    if (trimmed.startsWith('```')) {
      i++;
      final codeLines = <String>[];
      while (i < lines.length && !lines[i].trim().startsWith('```')) {
        codeLines.add(lines[i]);
        i++;
      }
      i++; // 跳过结束围栏
      for (final cl in codeLines) {
        out.write(_paraXml(cl.isEmpty ? ' ' : cl));
      }
      continue;
    }
    if (trimmed.startsWith('>')) {
      out.write(_paraXml(trimmed.replaceFirst(RegExp(r'^>\s?'), ''), indentTwips: 420));
      i++;
      continue;
    }
    out.write(_paraXml(trimmed));
    i++;
  }
  return out.toString();
}

const _stylesXml = '''<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:eastAsia="Microsoft YaHei"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style>
<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:keepNext/><w:qFormat/><w:pPr><w:outlineLvl w:val="0"/><w:spacing w:before="300" w:after="140"/></w:pPr><w:rPr><w:b/><w:sz w:val="36"/><w:szCs w:val="36"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:keepNext/><w:qFormat/><w:pPr><w:outlineLvl w:val="1"/><w:spacing w:before="240" w:after="120"/></w:pPr><w:rPr><w:b/><w:sz w:val="30"/><w:szCs w:val="30"/></w:rPr></w:style>
<w:style w:type="paragraph" w:styleId="Heading3"><w:name w:val="heading 3"/><w:basedOn w:val="Normal"/><w:keepNext/><w:qFormat/><w:pPr><w:outlineLvl w:val="2"/><w:spacing w:before="200" w:after="100"/></w:pPr><w:rPr><w:b/><w:sz w:val="26"/><w:szCs w:val="26"/></w:rPr></w:style>
</w:styles>''';

/// 把（预览提取的）Markdown 正文生成完整 .docx 字节。
Uint8List ziBuildDocxBytes(String markdown) {
  final document =
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
      '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>'
      '${ziDocxBodyXml(markdown)}'
      '<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>'
      '</w:body></w:document>';
  const contentTypes =
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
      '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
      '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
      '<Default Extension="xml" ContentType="application/xml"/>'
      '<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>'
      '<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>'
      '</Types>';
  const rels =
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>'
      '</Relationships>';
  const docRels =
      '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
      '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
      '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>'
      '</Relationships>';
  return ziZipStore({
    '[Content_Types].xml': utf8.encode(contentTypes),
    '_rels/.rels': utf8.encode(rels),
    'word/document.xml': utf8.encode(document),
    'word/styles.xml': utf8.encode(_stylesXml),
    'word/_rels/document.xml.rels': utf8.encode(docRels),
  });
}
