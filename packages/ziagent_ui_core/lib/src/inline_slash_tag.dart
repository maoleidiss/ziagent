import 'package:flutter/widgets.dart';

/// 输入栏内联斜杠/模式标签（双端共源）：桌面内联在编辑流中，手机置于输入栏上方一行；
/// [leading] 为可选前置图标（平台各自提供），尾部 × 触发 [onRemove]。
class ZiInlineSlashTag extends StatelessWidget {
  const ZiInlineSlashTag({
    super.key,
    required this.label,
    required this.foreground,
    required this.background,
    this.leading,
    this.onTap,
    this.onRemove,
  });

  final String label;
  final Color foreground;
  final Color background;
  final Widget? leading;
  final VoidCallback? onTap;
  final VoidCallback? onRemove;

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: onTap,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3.5),
        decoration: BoxDecoration(color: background, borderRadius: BorderRadius.circular(9)),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (leading != null) ...[leading!, const SizedBox(width: 5)],
            Text(label, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: foreground, height: 1.2)),
            if (onRemove != null)
              GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: onRemove,
                child: Padding(
                  padding: const EdgeInsets.only(left: 5),
                  child: Text('×', style: TextStyle(fontSize: 14, height: 1.0, color: foreground)),
                ),
              ),
          ],
        ),
      ),
    );
  }
}
