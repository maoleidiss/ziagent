import 'package:flutter/widgets.dart';

/// 厂商标识规格：缩写字标 + 品牌色（离线内置、无网络图片，低内存首选呈现）。
class ZiProviderBadgeSpec {
  const ZiProviderBadgeSpec(this.abbr, this.color, [this.foreground = const Color(0xFFFFFFFF)]);
  final String abbr;
  final Color color;
  final Color foreground;
}

/// 模型供应商 / 模型厂商徽章：圆角方块 + 品牌渐变底 + 缩写字标。
class ZiProviderBadge extends StatelessWidget {
  const ZiProviderBadge({super.key, required this.spec, this.size = 22, this.dimmed = false});
  final ZiProviderBadgeSpec spec;
  final double size;
  final bool dimmed;

  @override
  Widget build(BuildContext context) {
    final abbr = spec.abbr.isEmpty ? '?' : spec.abbr;
    return Opacity(
      opacity: dimmed ? 0.42 : 1,
      child: Container(
        width: size,
        height: size,
        decoration: BoxDecoration(
          gradient: LinearGradient(
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
            colors: [spec.color, spec.color.withValues(alpha: 0.72)],
          ),
          borderRadius: BorderRadius.circular(size * 0.28),
          
        ),
        child: Center(
          child: Text(
            abbr,
            maxLines: 1,
            style: TextStyle(
              color: spec.foreground,
              fontSize: size * (abbr.length >= 3 ? 0.30 : abbr.length == 2 ? 0.37 : 0.46),
              fontWeight: FontWeight.w800,
              height: 1,
            ),
          ),
        ),
      ),
    );
  }
}

/// 按供应商标识（id/名称/地址）或模型名家族解析厂商徽章：已知厂商用品牌字标，未知用名称首字母 + 稳定配色。
ZiProviderBadgeSpec ziProviderBadgeSpec({String? providerId, String? name, String? baseUrl, String? modelId}) {
  const white = Color(0xFFFFFFFF);
  ZiProviderBadgeSpec spec(String abbr, int color, [Color fg = white]) => ZiProviderBadgeSpec(abbr, Color(color), fg);
  final model = (modelId ?? '').trim().toLowerCase();
  final short = model.contains('/') ? model.split('/').last : model;
  // 模型家族优先（如 muse-* 属 Meta、claude-* 属 Anthropic），模型行据此显示真实厂商。
  if (short.startsWith('muse-') || short.startsWith('llama') || short.contains('muse-spark') || short.contains('muse-ember')) {
    return spec('M', 0xFF0082FB);
  }
  if (short.startsWith('claude')) return spec('A', 0xFFD97757);
  if (short.startsWith('gemini') || short.startsWith('gemma')) return spec('G', 0xFF4285F4);
  if (short.startsWith('deepseek')) return spec('DS', 0xFF4D6BFE);
  if (short.startsWith('glm') || short.startsWith('chatglm')) return spec('GL', 0xFF2B5CFF);
  if (short.startsWith('qwen')) return spec('Qw', 0xFFFF6A00);
  if (short.startsWith('kimi') || short.startsWith('moonshot')) return spec('Ki', 0xFF23272F);
  if (short.startsWith('minimax')) return spec('MM', 0xFFEB3352);
  if (short.startsWith('grok')) return spec('X', 0xFF111111);
  if (short.startsWith('mistral') || short.startsWith('mixtral') || short.startsWith('codestral')) return spec('Mi', 0xFFFF7000);
  if (short.startsWith('doubao') || short.startsWith('seed-')) return spec('Do', 0xFF325AE4);
  if (short.startsWith('hunyuan')) return spec('Tx', 0xFF0052D9);
  if (short.startsWith('mimo') || short.startsWith('xiaomi')) return spec('Xm', 0xFFFF6900);
  if (short.startsWith('gpt-') || short.startsWith('chatgpt') || RegExp(r'^o\d').hasMatch(short)) return spec('OA', 0xFF10A37F);

  final pid = (providerId ?? '').trim().toLowerCase();
  final hay = '$pid ${name ?? ''} ${baseUrl ?? ''}'.toLowerCase();
  bool has(String needle) => hay.contains(needle);
  // 本地代理 / 内置回环优先于聚合别名，避免把本地中转误标为上游厂商。
  if (has('127.0.0.1') || has('localhost') || pid.contains('proxy') || pid.contains('local') || pid == 'cpa_gemini' || pid.startsWith('cpa')) {
    return spec('Lo', 0xFF64748B);
  }
  if (has('opencode') || pid == 'go') return spec('OC', 0xFF111111, const Color(0xFF6EE7C8));
  if (has('openrouter')) return spec('OR', 0xFF6566F1);
  if (has('anthropic') || has('claude')) return spec('A', 0xFFD97757);
  if (has('openai') || has('chatgpt')) return spec('OA', 0xFF10A37F);
  if (has('google') || has('gemini') || has('deepmind')) return spec('G', 0xFF4285F4);
  if (has('deepseek')) return spec('DS', 0xFF4D6BFE);
  if (has('dashscope') || has('alibaba') || has('qwen')) return spec('Qw', 0xFFFF6A00);
  if (has('zhipu') || has('zai') || has('glm')) return spec('GL', 0xFF2B5CFF);
  if (has('moonshot') || has('kimi')) return spec('Ki', 0xFF23272F);
  if (has('minimax')) return spec('MM', 0xFFEB3352);
  if (has('xai') || has('grok')) return spec('X', 0xFF111111);
  if (has('mistral')) return spec('Mi', 0xFFFF7000);
  if (has('cohere')) return spec('C', 0xFF1F9D66);
  if (has('perplexity')) return spec('P', 0xFF20808D);
  if (has('meta')) return spec('M', 0xFF0082FB);
  if (has('vercel')) return spec('V', 0xFF111111);
  if (has('github')) return spec('GH', 0xFF24292F);
  if (has('azure')) return spec('Az', 0xFF0078D4);
  if (has('bedrock') || has('aws') || has('amazon')) return spec('AWS', 0xFFFF9900, const Color(0xFF111111));
  if (has('huggingface') || has('hugging')) return spec('HF', 0xFFFFD21E, const Color(0xFF111111));
  if (has('ollama')) return spec('Ol', 0xFFFFFFFF, const Color(0xFF111111));
  if (has('volcengine') || has('bytedance') || has('doubao')) return spec('Do', 0xFF325AE4);
  if (has('tencent') || has('hunyuan')) return spec('Tx', 0xFF0052D9);
  if (has('xiaomi') || has('mimo')) return spec('Xm', 0xFFFF6900);
  if (has('stepfun')) return spec('St', 0xFF6D28D9);
  if (has('nvidia')) return spec('NV', 0xFF76B900, const Color(0xFF111111));

  // 未知供应商：取名称/标识首字母缩写，配色由字符串稳定散列决定（同一供应商颜色恒定）。
  final raw = (name?.trim().isNotEmpty == true ? name!.trim() : pid).replaceAll(RegExp(r'[^A-Za-z0-9 ]'), ' ').trim();
  final words = raw.split(RegExp(r'\s+')).where((w) => w.isNotEmpty).toList();
  final abbr = words.isEmpty
      ? '?'
      : words.length == 1
          ? words.first.substring(0, words.first.length > 1 ? 2 : 1).toUpperCase()
          : '${words[0][0]}${words[1][0]}'.toUpperCase();
  const palette = [0xFF64748B, 0xFF0F766E, 0xFF7C3AED, 0xFF2563EB, 0xFFDB2777, 0xFFEA580C, 0xFF0891B2, 0xFF65A30D];
  var hash = 0;
  for (final unit in hay.codeUnits) {
    hash = (hash * 31 + unit) & 0x7fffffff;
  }
  return spec(abbr, palette[hash % palette.length]);
}
