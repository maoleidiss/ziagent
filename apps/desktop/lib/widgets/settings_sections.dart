part of 'settings_overlay.dart';

extension _ZiSettingsSubSections on _ZiSettingsViewState {
  Widget _buildThemeSection(ZiDesignPalette p, String lang) {
    final prefs = widget.prefs;
    final prefsNotifier = ref.read(themePrefsProvider.notifier);
    final wbNotifier = ref.read(workbenchProvider.notifier);
    final activeCard = p.presetId;

    final cards = [
      for (final (id, preset) in const [
        ('orange', ZiThemePreset.orange),
        ('ice', ZiThemePreset.ice),
        ('pureWhite', ZiThemePreset.pureWhite),
        ('deepBlue', ZiThemePreset.deepBlue),
        ('pureBlack', ZiThemePreset.pureBlack),
      ])
        _ThemePresetCard(
          swatchId: id,
          title: ZiStrings.tr(lang, 'theme.preset.$id.name'),
          subtitle: ZiStrings.tr(lang, 'theme.preset.$id.desc'),
          tag: ZiStrings.tr(lang, 'theme.preset.$id.tag'),
          selected: activeCard == id,
          palette: p,
          onTap: () {
            prefsNotifier.update((x) => x.copyWith(preset: preset));
            wbNotifier.showToast(ZiStrings.tr(lang, 'theme.switchedToast', {
              'name': ZiStrings.tr(lang, 'theme.preset.$id.name'),
            }));
          },
        ),
    ];

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(title: ZiStrings.tr(lang, 'theme.title'), palette: p),
        Text(ZiStrings.tr(lang, 'theme.group.presets'), style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),

        const SizedBox(height: 12),
        LayoutBuilder(
          builder: (context, box) {
            final cols = box.maxWidth >= 640 ? 3 : (box.maxWidth >= 420 ? 2 : 1);
            final cardW = ((box.maxWidth - 11.0 * (cols - 1)) / cols).clamp(160.0, box.maxWidth);
            return Wrap(
              spacing: 11,
              runSpacing: 11,
              children: [
                for (final card in cards) SizedBox(width: cardW, child: card),
              ],
            );
          },
        ),
        const SizedBox(height: 28),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'theme.group.frost'),
          headTrailing: ZiButton(
            label: ZiStrings.tr(lang, 'theme.frost.reset'),
            variant: ZiButtonVariant.link,
            palette: p,
            onTap: () {
              prefsNotifier.update((x) => x.copyWith(
                    frostOpacity: ZiDesignMetrics.defaultFrostOpacity,
                    frostBlur: ZiDesignMetrics.defaultFrostBlur,
                    frostSaturation: ZiDesignMetrics.defaultFrostSaturation,
                    frostHighlight: 0.55,
                    desktopBackdropOpacity: 0.0,
                  ));
              wbNotifier.showToast(ZiStrings.tr(lang, 'theme.frost.resetToast'));
            },
          ),
          palette: p,
          rows: [
            _sliderRow(p, lang, 'theme.frost.blur.label', 'theme.frost.blur.desc',
                value: prefs.frostBlur, min: 0, max: 40, step: 1, unit: 'px',
                onChanged: (v) => prefsNotifier.update((x) => x.copyWith(frostBlur: v)),
                onChangeEnd: (_) => prefsNotifier.flushSave()),
            _sliderRow(p, lang, 'theme.frost.saturation.label', 'theme.frost.saturation.desc',
                value: (prefs.frostSaturation * 100).roundToDouble(), min: 80, max: 200, step: 5, unit: '%',
                onChanged: (v) => prefsNotifier.update((x) => x.copyWith(frostSaturation: v / 100.0)),
                onChangeEnd: (_) => prefsNotifier.flushSave()),
            _ThemeAdvancedBlock(
              palette: p,
              lang: lang,
              rows: [
            _sliderRow(p, lang, 'theme.frost.opacity.label', 'theme.frost.opacity.desc',
                value: (prefs.frostOpacity * 100).roundToDouble(), min: 20, max: 100, step: 1, unit: '%',
                onChanged: (v) => prefsNotifier.update((x) => x.copyWith(frostOpacity: v / 100.0)),
                onChangeEnd: (_) => prefsNotifier.flushSave()),
            _sliderRow(p, lang, 'theme.frost.highlight.label', 'theme.frost.highlight.desc',
                value: (prefs.frostHighlight * 100).roundToDouble(), min: 0, max: 100, step: 5, unit: '%',
                onChanged: (v) => prefsNotifier.update((x) => x.copyWith(frostHighlight: v / 100.0)),
                onChangeEnd: (_) => prefsNotifier.flushSave()),
            _sliderRow(p, lang, 'theme.frost.desktopBackdrop.label', 'theme.frost.desktopBackdrop.desc',
                value: (prefs.desktopBackdropOpacity * 100).roundToDouble(), min: 0, max: 100, step: 5, unit: '%',
                onChanged: (v) => prefsNotifier.update((x) => x.copyWith(desktopBackdropOpacity: v / 100.0)),
                onChangeEnd: (_) => prefsNotifier.flushSave()),
              ],
            ),
          ],
        ),
        const SizedBox(height: 28),

      ],
    );
  }

  Widget _buildArchiveSection(WorkbenchState wb, ZiDesignPalette p, String lang) {
    final notifier = ref.read(workbenchProvider.notifier);
    final q = _archiveQuery.trim().toLowerCase();
    final items = wb.archivedSessions.where((a) => q.isEmpty || a.title.toLowerCase().contains(q)).toList();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(title: ZiStrings.tr(lang, 'archive.title'), palette: p),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'archive.group.policy'),
          palette: p,
          rows: [
            _segmentRow<String>(
              p, lang, 'archive.auto.label', 'archive.auto.desc', widget.prefs.autoArchiveDays,
              const [('never', 'archive.auto.never'), ('30', 'archive.auto.30'), ('90', 'archive.auto.90')],
              (d) => _setPref((x) => x.copyWith(autoArchiveDays: d)),
            ),
          ],
        ),
        const SizedBox(height: 28),
        Row(
          children: [
            Expanded(child: Text(ZiStrings.tr(lang, 'archive.group.list'), style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink))),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
              decoration: BoxDecoration(color: p.ink.withValues(alpha: p.isDark ? 0.12 : 0.06), borderRadius: BorderRadius.circular(999)),
              child: ZiHopNumber(
                text: '${wb.archivedSessions.length}',
                suffix: lang == 'en' ? ' archived' : ' 条归档',
                style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.muted),
              ),
            ),
          ],
        ),
        const SizedBox(height: 10),
        Row(
          children: [
            Expanded(
              child: ZiTextFieldBox(
                controller: _archiveSearchCtrl,
                focusNode: _archiveSearchFocus,
                palette: p,
                leadingIcon: 'search',
                placeholder: ZiStrings.tr(lang, 'archive.searchPlaceholder'),
                radius: 8,
                padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                backgroundColor: p.surface.withValues(alpha: 0.78),
                borderColor: _archiveSearchFocus.hasFocus ? p.brandRing : p.line,
                onChanged: (v) => _mutate(() => _archiveQuery = v),
              ),
            ),
            if (wb.archivedSessions.isNotEmpty) ...[
              const SizedBox(width: 8),
              ZiButton(
                label: ZiStrings.tr(lang, 'archive.restoreAllBtn'),
                palette: p,
                onTap: () {
                  for (final a in List.of(wb.archivedSessions)) {
                    notifier.restoreArchived(a);
                  }
                  _mutate(() => _confirmClearArchive = false);
                },
              ),
              const SizedBox(width: 6),
              if (_confirmClearArchive)
                ZiConfirmPair(
                  confirmLabel: ZiStrings.tr(lang, 'archive.confirmClearBtn'),
                  cancelLabel: ZiStrings.tr(lang, 'archive.cancelBtn'),
                  palette: p,
                  onConfirm: () {
                    for (final a in List.of(wb.archivedSessions)) {
                      notifier.deleteArchived(a.sessionId);
                    }
                    _mutate(() => _confirmClearArchive = false);
                  },
                  onCancel: () => _mutate(() => _confirmClearArchive = false),
                )
              else
                ZiButton(label: ZiStrings.tr(lang, 'archive.clearAllBtn'), variant: ZiButtonVariant.danger, palette: p, onTap: () => _mutate(() => _confirmClearArchive = true)),
            ],
          ],
        ),
        const SizedBox(height: 10),
        ZiGlassCard(
          palette: p,
          useGradient: true,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (wb.archivedSessions.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 28),
                  child: Column(
                    children: [
                      Text(ZiStrings.tr(lang, 'archive.emptyTitle'), style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),
                      const SizedBox(height: 5),
                      Text(ZiStrings.tr(lang, 'archive.emptyDesc'), textAlign: TextAlign.center, style: TextStyle(fontSize: 12.2, color: p.muted, height: 1.55)),
                    ],
                  ),
                )
              else if (items.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
                  child: Center(child: Text(ZiStrings.tr(lang, 'archive.noMatch'), style: TextStyle(fontSize: 12.5, color: p.muted))),
                )
              else
                for (var i = 0; i < items.length; i++) ...[
                  if (i > 0) ziDivider(p),
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
                    child: Row(
                      children: [
                        ZiIcon('archive', size: 15, color: p.muted),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(items[i].title, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink)),
                              const SizedBox(height: 2),
                              Text('ID: ${items[i].sessionId}', style: ZiTypography.mono(fontSize: 11, color: p.muted)),
                            ],
                          ),
                        ),
                        if (_confirmDeleteArchiveId == items[i].sessionId)
                          ZiConfirmPair(
                            confirmLabel: ZiStrings.tr(lang, 'archive.confirmDeleteBtn'),
                            cancelLabel: ZiStrings.tr(lang, 'archive.cancelBtn'),
                            palette: p,
                            onConfirm: () {
                              notifier.deleteArchived(items[i].sessionId);
                              _mutate(() => _confirmDeleteArchiveId = null);
                            },
                            onCancel: () => _mutate(() => _confirmDeleteArchiveId = null),
                          )
                        else ...[
                          ZiButton(label: ZiStrings.tr(lang, 'archive.restoreBtn'), palette: p, onTap: () => notifier.restoreArchived(items[i])),
                          const SizedBox(width: 6),
                          ZiButton(label: ZiStrings.tr(lang, 'archive.deleteBtn'), variant: ZiButtonVariant.danger, palette: p, onTap: () => _mutate(() => _confirmDeleteArchiveId = items[i].sessionId)),
                        ],
                      ],
                    ),
                  ),
                ],
            ],
          ),
        ),
      ],
    );
  }
}

class _ThemePresetCard extends StatelessWidget {
  const _ThemePresetCard({
    required this.swatchId,
    required this.title,
    required this.subtitle,
    required this.tag,
    required this.selected,
    required this.palette,
    required this.onTap,
  });

  final String swatchId;
  final String title;
  final String subtitle;
  final String tag;
  final bool selected;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final bgGrad = switch (swatchId) {
      'deepBlue' || 'dark' => const LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFF0A0F1A), Color(0xFF05070B), Color(0xFF0E1729)]),
      'pureBlack' => const LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFF0D0D0D), Color(0xFF040404), Color(0xFF161616)]),
      'pureWhite' => const LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFFFFFFFF), Color(0xFFFAFAFC), Color(0xFFF3F4F6)]),
      'ice' => const LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: [Color(0xFFDBEAFE), Color(0xFFFFFFFF), Color(0xFFBFDBFE)]),
      _ => const SweepGradient(center: Alignment(-0.1, -0.04), colors: [Color(0xFFFBD5B5), Color(0xFFFEEBD2), Color(0xFFFFF9F2), Color(0xFFFCD7D2), Color(0xFFFCE0BE), Color(0xFFFBD5B5)]),
    };

    return ZiHoverTap(
      pressScale: 0.98,
      hoverScale: selected ? null : 1.01,
      scaleDuration: const Duration(milliseconds: 150),
      onTap: onTap,
      builder: (_, hovered, _) {
        final cardBg = selected
            ? Color.alphaBlend(
                p.brand.withValues(alpha: p.isDark ? 0.08 : 0.045),
                p.surface.withValues(alpha: p.isDark ? 0.62 : 0.96),
              )
            : p.surface.withValues(alpha: p.isDark ? 0.45 : (hovered ? 0.96 : 0.88));
        return AnimatedContainer(
          duration: const Duration(milliseconds: 160),
          curve: ZiMotion.out,
          padding: const EdgeInsets.all(9),
          decoration: BoxDecoration(
            color: cardBg,
            borderRadius: BorderRadius.circular(11),
            border: Border.all(color: selected ? p.brand : p.line, width: selected ? 1.8 : 1.0),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              AspectRatio(
                aspectRatio: 16 / 10,
                child: ClipRRect(
                  borderRadius: BorderRadius.circular(7),
                  child: DecoratedBox(
                    decoration: BoxDecoration(gradient: bgGrad, borderRadius: BorderRadius.circular(7)),
                    child: CustomPaint(painter: _ThemeSwatchPainter(swatchId)),
                  ),
                ),
              ),
              const SizedBox(height: 9),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 2),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(
                      children: [
                        Expanded(child: Text(title, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink))),
                        ZiBadge(
                          label: tag,
                          color: selected ? p.brand : p.muted,
                          backgroundColor: selected ? p.brandSoft : p.ink.withValues(alpha: p.isDark ? 0.12 : 0.06),
                          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                        ),
                      ],
                    ),
                    const SizedBox(height: 3),
                    Text(subtitle, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.5, height: 1.45, color: p.muted)),
                  ],
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _ThemeSwatchPainter extends CustomPainter {
  const _ThemeSwatchPainter(this.swatchId);
  final String swatchId;

  static ZiDesignPalette _paletteFor(String id) {
    final preset = switch (id) {
      'deepBlue' || 'dark' => ZiThemePreset.deepBlue,
      'pureBlack' => ZiThemePreset.pureBlack,
      'pureWhite' => ZiThemePreset.pureWhite,
      'ice' => ZiThemePreset.ice,
      _ => ZiThemePreset.orange,
    };
    return ZiThemePrefs(preset: preset).resolvePalette();
  }

  @override
  void paint(Canvas canvas, Size size) {
    final sp = _paletteFor(swatchId);
    final paper = sp.paper, surf = sp.surface, sel = sp.selected, bubble = sp.bubble;
    final line = sp.line, ink = sp.ink, muted = sp.muted, accent = sp.brand;
    final w = size.width, h = size.height;
    final bp = Paint()..color = line..style = PaintingStyle.stroke..strokeWidth = 1.0;
    void box(Rect r, Color c, double rad, {bool border = false}) {
      final rr = RRect.fromRectAndRadius(r, Radius.circular(rad));
      canvas.drawRRect(rr, Paint()..color = c);
      if (border) canvas.drawRRect(rr, bp);
    }

    canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(0.5, 0.5, w - 1, h - 1), const Radius.circular(7)), bp);
    final sbW = w * 0.30, rightW = w - sbW - 4, tabW = rightW * 0.48, innerL = sbW + 7, innerW = rightW - 14, midY = (h - 26) * 0.52;
    for (var d = 0; d < 3; d++) {
      canvas.drawCircle(Offset(8 + d * 7.0, 9), 2, Paint()..color = muted.withValues(alpha: 0.45));
    }
    for (final (r, c, rad) in [
      (Rect.fromLTWH(6, 17, sbW - 18, 5), sel, 3.0),
      (Rect.fromLTWH(6, 27, 32, 5), muted.withValues(alpha: 0.24), 3.0),
      (Rect.fromLTWH(6, 37, 26, 5), muted.withValues(alpha: 0.24), 3.0),
    ]) {
      box(r, c, rad);
    }
    box(Rect.fromLTWH(sbW, 2.5, tabW, 10), paper, 3, border: true);
    box(Rect.fromLTWH(sbW + 5, 5.75, (tabW - 10) * 0.65, 3.5), ink.withValues(alpha: 0.6), 2);
    box(Rect.fromLTWH(sbW, 15, rightW, h - 19), paper, 5, border: true);
    box(Rect.fromLTWH(innerL + innerW * 0.34, 22, innerW * 0.66, 10), bubble, 4, border: true);
    canvas.drawCircle(Offset(innerL + 3, midY), 3, Paint()..color = accent);
    box(Rect.fromLTWH(innerL + 10, midY - 2, innerW * 0.56, 4), muted.withValues(alpha: 0.45), 2);
    box(Rect.fromLTWH(innerL, h - 23, innerW, 12), surf, 4, border: true);
    box(Rect.fromLTWH(innerL + innerW - 10, h - 21, 8, 8), accent, 3);
  }

  @override
  bool shouldRepaint(covariant _ThemeSwatchPainter old) => old.swatchId != swatchId;
}

/// 主题高级质感收纳：填充不透明度 / 玻璃高光 / 壁纸透映默认合上，需要时展开调节。
class _ThemeAdvancedBlock extends StatefulWidget {
  const _ThemeAdvancedBlock({required this.palette, required this.lang, required this.rows});

  final ZiDesignPalette palette;
  final String lang;
  final List<Widget> rows;

  @override
  State<_ThemeAdvancedBlock> createState() => _ThemeAdvancedBlockState();
}

class _ThemeAdvancedBlockState extends State<_ThemeAdvancedBlock> {
  bool _open = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final lang = widget.lang;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () => setState(() => _open = !_open),
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 10),
          child: Row(children: [
            Expanded(child: Text(lang == 'en' ? 'Advanced finish' : '高级质感', style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink))),
            Text(_open ? (lang == 'en' ? 'Collapse' : '收起') : (lang == 'en' ? 'Expand' : '展开'), style: TextStyle(fontSize: 12, color: p.brand)),
          ]),
        ),
      ),
      ZiCollapsible(expanded: _open, child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: widget.rows)),
    ]);
  }
}

class _LabeledSlider extends StatefulWidget {
  const _LabeledSlider({
    required this.value, required this.min, required this.max, required this.step, required this.unit,
    required this.palette, this.onChanged, this.onChangeEnd, this.valueWidth = 40,
  });

  final double value, min, max, step, valueWidth;
  final String unit;
  final ZiDesignPalette palette;
  final ValueChanged<double>? onChanged, onChangeEnd;

  @override
  State<_LabeledSlider> createState() => _LabeledSliderState();
}

class _LabeledSliderState extends State<_LabeledSlider> {
  double? _dragValue;
  bool _dragging = false;

  double _quantize(double dx, double width) {
    // 与思考滑条一致：拇指圆在轨道内部，中心行程 = (轨道宽 - 拇指直径)。
    const thumb = 22.0;
    final inner = math.max(1.0, width - thumb);
    final center = dx.clamp(thumb / 2, thumb / 2 + inner);
    final raw = widget.min + ((center - thumb / 2) / inner).clamp(0.0, 1.0) * (widget.max - widget.min);
    return ((raw / widget.step).round() * widget.step).clamp(widget.min, widget.max);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final shown = _dragValue ?? widget.value;
    final frac = widget.max <= widget.min ? 0.0 : ((shown - widget.min) / (widget.max - widget.min)).clamp(0.0, 1.0);
    return Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        SizedBox(
          width: 140,
          child: LayoutBuilder(
            builder: (context, box) {
              final w = box.maxWidth;
              void handleDrag(double dx) {
                final next = _quantize(dx, w);
                if (_dragValue == next) return;
                setState(() => _dragValue = next);
                widget.onChanged?.call(next);
              }

              void handleEnd() {
                final committed = _dragValue;
                if (committed != null) {
                  setState(() => _dragValue = null);
                  widget.onChangeEnd?.call(committed);
                }
              }

              return GestureDetector(
                onTapDown: (d) => handleDrag(d.localPosition.dx),
                onTapUp: (d) {
                  _dragging = false;
                  handleDrag(d.localPosition.dx);
                  handleEnd();
                },
                onTapCancel: () {
                  if (!_dragging && _dragValue != null) setState(() => _dragValue = null);
                },
                onHorizontalDragStart: (d) {
                  _dragging = true;
                  handleDrag(d.localPosition.dx);
                },
                onHorizontalDragUpdate: (d) => handleDrag(d.localPosition.dx),
                onHorizontalDragEnd: (_) {
                  _dragging = false;
                  handleEnd();
                },
                onHorizontalDragCancel: () {
                  _dragging = false;
                  handleEnd();
                },
                behavior: HitTestBehavior.opaque,
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: SizedBox(
                    height: 28,
                    child: Stack(
                      alignment: Alignment.centerLeft,
                      children: [
Container(
height: 28,
decoration: BoxDecoration(
color: p.ink.withValues(alpha: p.isDark ? 0.18 : 0.14),
                            borderRadius: BorderRadius.circular(999),
                          ),
                        ),
                        Container(width: w * frac, height: 28, decoration: BoxDecoration(color: p.brand, borderRadius: BorderRadius.circular(999))),
Positioned(
left: ((w - 22) * frac).clamp(0.0, math.max(0.0, w - 22)),
top: 3,
child: Container(
width: 22,
height: 22,
                            decoration: BoxDecoration(
                              shape: BoxShape.circle,
                              color: p.surface,
                              border: Border.all(color: p.brand, width: 2),
                              boxShadow: const [BoxShadow(color: Color(0x38000000), blurRadius: 3, offset: Offset(0, 1))],
                            ),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              );
            },
          ),
        ),
        const SizedBox(width: 8),
        SizedBox(
          width: widget.valueWidth,
          child: Align(
            alignment: Alignment.centerRight,
            child: ZiHopNumber(
              text: '${shown.round()}',
              suffix: widget.unit,
              style: ZiTypography.mono(fontSize: 11, fontWeight: FontWeight.w500, color: p.muted),
            ),
          ),
        ),
      ],
    );
  }
}
