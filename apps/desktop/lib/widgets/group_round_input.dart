import 'package:flutter/widgets.dart';

import '../protocol/models.dart';
import '../theme/design_tokens.g.dart';
import 'zi_controls.dart';

class ZiGroupRoundInput extends StatefulWidget {
  const ZiGroupRoundInput({super.key, required this.initialValue, required this.palette, required this.en, this.onChanged, this.onSave});
  final int initialValue;
  final ZiDesignPalette palette;
  final bool en;
  final ValueChanged<int?>? onChanged;
  final ValueChanged<int>? onSave;

  @override
  State<ZiGroupRoundInput> createState() => _ZiGroupRoundInputState();
}

class _ZiGroupRoundInputState extends State<ZiGroupRoundInput> {
  late final _ctrl = TextEditingController(text: '${widget.initialValue}');
  final _focus = FocusNode();
  late int? _value = widget.initialValue;

  void _save() {
    final value = _value;
    if (value != null && value != widget.initialValue) widget.onSave?.call(value);
  }

  @override
  void dispose() {
    _ctrl.dispose();
    _focus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, en = widget.en;
    final value = _value;

    return Wrap(spacing: 8, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: [
      SizedBox(width: 76, child: ZiTextFieldBox(
        controller: _ctrl, focusNode: _focus, palette: p, keyboardType: TextInputType.number,
        borderColor: value == null ? p.danger : null,
        onChanged: (text) {
          setState(() => _value = parseGroupRoundLimit(text));
          widget.onChanged?.call(_value);
        },
        onSubmitted: widget.onSave == null ? null : (_) => _save(),
      )),
      Text(value != null ? '2–999' : (en ? 'Enter an integer from 2 to 999' : '请输入 2–999 的整数'),
          style: TextStyle(fontSize: 11.5, color: value == null ? p.danger : p.muted)),
      if (widget.onSave != null)
        ZiButton(label: en ? 'Save' : '保存', palette: p, enabled: value != null && value != widget.initialValue, onTap: _save),
    ]);
  }
}
