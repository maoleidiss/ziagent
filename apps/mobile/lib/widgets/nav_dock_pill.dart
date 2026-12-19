part of 'nav_dock_and_stage.dart';

extension _NavDockPillExt on _ZiMobilePerspectiveShellState {
  void _beginNavScrub() {
    if (_navScrubbing) return;
    _navHoldTimer?.cancel();
    _navAutoCloseTimer?.cancel();
    _navReleaseCtrl.stop();
    if (widget.state.drawerOpen) {
      widget.onToggleDrawer(false);
    }
    final rb = _dockKey.currentContext?.findRenderObject() as RenderBox?;
    if (rb != null) {
      _navDockTopY = rb.localToGlobal(Offset.zero).dy;
    }
    _navStartIdx = _indexOfTab(widget.state.tab);
    _navLastHighlightIdx = _navStartIdx;
    _navRenderY = _navStartIdx * _navItemStep;
    _navTargetY = _navRenderY;
    _navVel = 0;
    _navLensScaleX = 1;
    _navLensScaleY = 1;
    final nowUs = DateTime.now().microsecondsSinceEpoch;
    _navEnterStartUs = nowUs;
    _navLastTickUs = nowUs;
    _suppressDockTapUntilUs = nowUs + 450000;

    if (!_navStartedOnTrigger ||
        (_navLastClientY - _navDockTopY - _navTrayOffset) >= -14) {
      _navHasEnteredTray = true;
      _navTargetY = _mapFingerToIndicatorY(_navLastClientY);
    } else {
      _navHasEnteredTray = false;
    }

    _mutate(() {
      _dockOpen = true;
      _navScrubbing = true;
      _fanFlying = true;
      _blurSuspended = true;
      _fanProgrammaticQuick = false;
      _fanReleaseSnapshot = const {};
    });
    ZiHaptics.medium();

    _navScrubTicker ??= createTicker(_onNavScrubTick);
    if (!_navScrubTicker!.isActive) _navScrubTicker!.start();
  }

  void _onNavScrubTick(Duration _) {
    if (!_navScrubbing || !mounted) return;
    final nowUs = DateTime.now().microsecondsSinceEpoch;
    final elapsedUs = nowUs - _navLastTickUs;
    // 最高 90Hz 节流（10.5ms 间隔）
    if (elapsedUs < 10500) return;
    final dt = (elapsedUs / 1e6).clamp(0.001, 0.032);
    _navLastTickUs = nowUs;
    final enterRaw = ((nowUs - _navEnterStartUs) / 170000.0).clamp(0.0, 1.0);
    final enterEase = 1.0 - math.pow(1.0 - enterRaw, 3);

    final subSteps = dt > 0.018 ? 2 : 1;
    final h = dt / subSteps;
    for (var s = 0; s < subSteps; s++) {
      _navVel += ((_navTargetY - _navRenderY) * 480.0 - _navVel * 26.0) * h;
      _navRenderY += _navVel * h;
    }
    if ((_navTargetY - _navRenderY).abs() < 0.08 && _navVel.abs() < 2.0) {
      _navRenderY = _navTargetY;
      _navVel = 0;
    }

    final speedRatio = (_navVel.abs() / 1350.0).clamp(0.0, 1.0);
    final overStretch = _navRenderY < 0
        ? math.min(1.0, -_navRenderY / 24.0)
        : (_navRenderY > _navMaxY
            ? math.min(1.0, (_navRenderY - _navMaxY) / 24.0)
            : 0.0);
    final scaleLerp = 1.0 - math.exp(-24.0 * dt);
    _navLensScaleX +=
        ((1.0 + 0.30 * enterEase - 0.04 * speedRatio + 0.06 * overStretch) -
                _navLensScaleX) *
            scaleLerp;
    _navLensScaleY +=
        ((1.0 + 0.32 * enterEase + 0.16 * speedRatio - 0.07 * overStretch) -
                _navLensScaleY) *
            scaleLerp;

    final clampedY = _navRenderY.clamp(0.0, _navMaxY);
    final nearestIdx = (clampedY / _navItemStep).round().clamp(0, 4);
    if (nearestIdx != _navLastHighlightIdx) {
      ZiHaptics.tick();
    }
    _navLastHighlightIdx = nearestIdx;
    _fanBackdropOp = enterEase.toDouble();
    _scrubTickNotifier.value++;
  }

  void _finishNavScrub({required bool cancelled}) {
    if (!_navScrubbing) return;
    _navScrubTicker?.stop();

    final keepStart =
        cancelled || (_navStartedOnTrigger && !_navHasEnteredTray);
    final clampedY = _navTargetY.clamp(0.0, _navMaxY);
    final targetIdx = keepStart
        ? _navStartIdx
        : (clampedY / _navItemStep).round().clamp(0, 4);
    final targetTab = _tabs[targetIdx].$1;

    // 捕获当前扇形每张卡片姿态，平滑落定到 targetIdx
    final spec = _FanSpec.fromSize(_stageSize);
    final clampedCur = _navRenderY.clamp(0.0, _navMaxY);
    final scrubPos = (clampedCur / _navItemStep) +
        ((_navRenderY - clampedCur) / _navItemStep) * 0.32;
    final centerSc = spec.isWide ? 0.85 : 0.89;
    final snap = <int, _FanCardPose>{};
    for (var i = 0; i < _tabs.length; i++) {
      final dist = (i - scrubPos).abs();
      if (dist <= 1.45) {
        final deg = (i - scrubPos) * spec.stepDeg * _fanBackdropOp;
        final sc = 1.0 -
            (1.0 - (centerSc - (centerSc - spec.scale) * math.min(1.0, dist))) *
                _fanBackdropOp;
        final op =
            dist <= 0.45 ? 1.0 : math.max(0.0, 1.0 - (dist - 0.45) / 0.95);
        snap[i] = _FanCardPose(
          deg: deg,
          scale: sc,
          opacity: op,
          zOrder: dist < 0.5 ? 26 : (dist < 1.0 ? 24 : 22),
        );
      }
    }

    // 胶囊释放弹性过冲动画
    final endY = targetIdx * _navItemStep;
    final travelDir = (endY - _navRenderY) != 0
        ? (endY - _navRenderY).sign
        : (_navVel != 0 ? _navVel.sign : 0.0);
    _relStartY = _navRenderY;
    _relEndY = endY;
    _relOverY = endY +
        travelDir *
            math.min(3.5, (endY - _navRenderY).abs() * 0.11 + 1.4);
    _relStartSx = _navLensScaleX;
    _relStartSy = _navLensScaleY;
    _navReleaseCtrl.forward(from: 0.0);

    _mutate(() {
      _navScrubbing = false;
      _navLastHighlightIdx = targetIdx;
      _fanFromIdx = _navStartIdx;
      _fanToIdx = targetIdx;
      _fanProgrammaticQuick = false;
      _fanReleaseSnapshot = snap;
      _fanFlying = true;
    });
    _fanCtrl.duration = const Duration(milliseconds: 280);
    _fanCtrl.forward(from: 0.0);

    if (targetTab != widget.state.tab) {
      ZiHaptics.light();
      _pendingShellSwitchTab = targetTab;
      widget.onSelectTab(targetTab);
    }

    if (keepStart && _navStartedOnTrigger && !_navWasOpenAtDown) {
      // 长按触发但未进入托盘，保留展开
    } else {
      _navAutoCloseTimer?.cancel();
      _navAutoCloseTimer = Timer(const Duration(milliseconds: 220), () {
        if (mounted && !_navScrubbing && !widget.state.drawerOpen) {
          _mutate(() => _dockOpen = false);
        }
      });
    }
  }

  // ── 全局横滑仲裁：抽屉 ⇄ 扇形切页 ⇄ 动态/笔记 ─────────────────────────────

  Widget _buildNavDock(ZiMobilePalette p, int activeIdx) {
    final openProgress = widget.state.drawerOpen
        ? ((_drawerCtrl.value - 0.25) / 0.75).clamp(0.0, 1.0)
        : (_dockOpen ? 1.0 : 0.0);
    final dockH = 44.0 + openProgress * 160.0;
    final showTray = openProgress > 0.04;
    final highlighted = _navScrubbing ? _navLastHighlightIdx : activeIdx;

    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (e) {
        final localX = e.localPosition.dx - 10;
        final localY = e.localPosition.dy - 4;
        if (localX < -6 || localX > 50 || localY < -4 || localY > dockH + 6) {
          return;
        }
        final onTrigger = localY <= 44;
        final onTray = localY > 44;
        if (!onTrigger && !_dockOpen) return;
        if (!onTrigger && !onTray) return;
        _navHoldTimer?.cancel();
        _navPressActive = true;
        _navPointerId = e.pointer;
        _navStartedOnTrigger = onTrigger;
        _navWasOpenAtDown = _dockOpen;
        _navHasEnteredTray = !onTrigger;
        _navStartX = e.position.dx;
        _navStartY = e.position.dy;
        _navLastClientY = e.position.dy;
        final rb = _dockKey.currentContext?.findRenderObject() as RenderBox?;
        if (rb != null) _navDockTopY = rb.localToGlobal(Offset.zero).dy;
        _navHoldTimer = Timer(
          Duration(milliseconds: onTrigger ? 125 : 140),
          () {
            if (_navPressActive && !_navScrubbing) {
              _beginNavScrub();
            }
          },
        );
      },
      onPointerMove: (e) {
        if (!_navPressActive || e.pointer != _navPointerId) return;
        _navLastClientY = e.position.dy;
        final dx = e.position.dx - _navStartX;
        final dy = e.position.dy - _navStartY;
        if (!_navScrubbing) {
          final triggerSlide =
              dy.abs() >= 4 && dy.abs() >= dx.abs() * 0.50;
          if (triggerSlide) {
            _navHasEnteredTray = true;
            _beginNavScrub();
          } else if (dx.abs() > 38 && dx.abs() > dy.abs() * 2.0) {
            _navHoldTimer?.cancel();
            _navPressActive = false;
            _navPointerId = null;
            return;
          }
        }
        if (_navScrubbing) {
          if (!_navHasEnteredTray &&
              (dy.abs() >= 4 ||
                  (e.position.dy - _navDockTopY - _navTrayOffset) >= -14)) {
            _navHasEnteredTray = true;
          }
          if (_navHasEnteredTray) {
            _navTargetY = _mapFingerToIndicatorY(e.position.dy);
          }
        }
      },
      onPointerUp: (e) {
        if (!_navPressActive || e.pointer != _navPointerId) return;
        _navHoldTimer?.cancel();
        _navPressActive = false;
        _navPointerId = null;
        if (_navScrubbing) {
          _suppressDockTapUntilUs =
              DateTime.now().microsecondsSinceEpoch + 400000;
          _finishNavScrub(cancelled: false);
        }
      },
      onPointerCancel: (e) {
        if (!_navPressActive || e.pointer != _navPointerId) return;
        _navHoldTimer?.cancel();
        _navPressActive = false;
        _navPointerId = null;
        if (_navScrubbing) _finishNavScrub(cancelled: true);
      },
      child: Padding(
        padding: const EdgeInsets.fromLTRB(10, 4, 6, 10),
        child: ZiBlockShellSwipe(
          child: AnimatedContainer(
            key: _dockKey,
            duration:
                _dragLocked ? Duration.zero : const Duration(milliseconds: 340),
            curve: ZiMobileMotion.spring,
            width: 44,
            height: dockH,
            child: Stack(
              clipBehavior: Clip.none,
              children: [
                Positioned.fill(
                  child: ZiLiquidGlass(
                    palette: p,
                    borderRadius: BorderRadius.circular(22),
                    scope: GlassScope.dock,
                    child: const SizedBox.expand(),
                  ),
                ),
                Padding(
                  padding: const EdgeInsets.all(4),
                  child: SingleChildScrollView(
                    physics: const NeverScrollableScrollPhysics(),
                    clipBehavior: (openProgress < 0.96 && !_navScrubbing)
                        ? Clip.hardEdge
                        : Clip.none,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onTap: () {
                            if (DateTime.now().microsecondsSinceEpoch <
                                _suppressDockTapUntilUs) {
                              return;
                            }
                            if (_dockOpen) {
                              if (widget.state.drawerOpen) {
                                widget.onToggleDrawer(false);
                              }
                              _mutate(() => _dockOpen = false);
                            } else {
                              _mutate(() => _dockOpen = true);
                            }
                          },
                            child: ZiLiquidGlass(
                              palette: p,
                              scope: GlassScope.chip,
                              flat: true,
                              borderRadius: BorderRadius.circular(999),
                              backgroundOverride: _dockOpen ? p.glassTintActive : null,
                              edgeColorOverride: const Color(0x00000000),
                              
                              child: SizedBox(
                                width: 36,
                                height: 36,
                                child: Center(
                              child: AnimatedRotation(
                                turns: _dockOpen ? 0.125 : 0,
                                duration: const Duration(milliseconds: 340),
                                curve: ZiMobileMotion.spring,
                                child: ZiMobileIcon('grid', size: 17, color: p.fg),
                              ),
                            ),
                          ),
                        ),
                        ),
                        if (showTray) ...[
                          const SizedBox(height: 4),
                          Opacity(
                            opacity: openProgress,
                            child: Transform.translate(
                              offset: Offset(0, (1.0 - openProgress) * -14),
                              child: SizedBox(
                                width: 36,
                                height: _navItemStep * _tabs.length - 4,
                                child: Stack(
                                  clipBehavior: Clip.none,
                                  children: [
                                    // 弹簧液态玻璃指示圈（透亮渐变 + 亮边框 + 柔影，按住滑选时略微溢出 44px 胶囊边缘）
                                    AnimatedBuilder(
                                      animation: _navReleaseCtrl,
                                      builder: (_, _) {
                                        double y = highlighted * _navItemStep;
                                        double sx = 1.0, sy = 1.0;
                                        if (_navScrubbing) {
                                          y = _navRenderY;
                                          sx = _navLensScaleX;
                                          sy = _navLensScaleY;
                                        } else if (_navReleaseCtrl.isAnimating) {
                                          final t = _navReleaseCtrl.value;
                                          if (t < 0.54) {
                                            final u = Curves.easeOutBack
                                                .transform(t / 0.54);
                                            y = ui.lerpDouble(
                                                _relStartY, _relOverY, u)!;
                                            sx = ui.lerpDouble(
                                                _relStartSx, 1.045, u)!;
                                            sy = ui.lerpDouble(
                                                _relStartSy, 0.968, u)!;
                                          } else {
                                            final u = Curves.easeOut
                                                .transform((t - 0.54) / 0.46);
                                            y = ui.lerpDouble(
                                                _relOverY, _relEndY, u)!;
                                            sx = ui.lerpDouble(1.045, 1.0, u)!;
                                            sy = ui.lerpDouble(0.968, 1.0, u)!;
                                          }
                                        }
                                        return Positioned(
                                          top: y - 1.0,
                                          left: -1.0,
                                          child: Transform.scale(
                                            scaleX: sx,
                                            scaleY: sy,
                                            child: AnimatedContainer(
                                              duration: _navScrubbing
                                                  ? Duration.zero
                                                  : const Duration(
                                                      milliseconds: 300),
                                              curve: ZiMobileMotion.spring,
                                              width: 38,
                                              height: 38,
                                              decoration: BoxDecoration(
                                                shape: BoxShape.circle,
                                                gradient: LinearGradient(
                                                  begin: Alignment.topLeft,
                                                  end: Alignment.bottomRight,
                                                  colors: _navScrubbing
                                                      ? const [Color(0x9EFFFFFF), Color(0x4DFFFFFF)]
                                                      : const [Color(0xB8FFFFFF), Color(0x66FFFFFF)],
                                                ),
                                                border: Border.all(color: const Color(0xE6FFFFFF), width: 1),
                                                
                                              ),
                                              child: _navScrubbing
                                                  ? DecoratedBox(
                                                      decoration: BoxDecoration(
                                                        shape: BoxShape.circle,
                                                        gradient: LinearGradient(
                                                          begin: Alignment.topLeft,
                                                          end: Alignment
                                                              .bottomRight,
                                                          colors: [
                                                            const Color(
                                                                0x59FFFFFF),
                                                            const Color(
                                                                0x00FFFFFF),
                                                          ],
                                                        ),
                                                      ),
                                                    )
                                                  : null,
                                            ),
                                          ),
                                        );
                                      },
                                    ),
                                    // 5 个导航项（带接近放大缩放）
                                    for (var i = 0; i < _tabs.length; i++)
                                      Positioned(
                                        top: i * _navItemStep,
                                        left: 0,
                                        child: GestureDetector(
                                          behavior: HitTestBehavior.opaque,
                                          onTap: () {
                                            if (DateTime.now().microsecondsSinceEpoch < _suppressDockTapUntilUs) return;
                                            _switchToTab(_tabs[i].$1);
                                          },
                                          child: Builder(
                                            builder: (_) {
                                              var proxScale = 1.0;
                                              if (_navScrubbing) {
                                                final clamped = _navRenderY.clamp(
                                                    0.0, _navMaxY);
                                                final scrubPos =
                                                    clamped / _navItemStep;
                                                final dist = (i - scrubPos).abs();
                                                if (dist < 0.88) {
                                                  proxScale = 1.0 +
                                                      0.16 * (1.0 - dist / 0.88);
                                                }
                                              }
                                              return Transform.scale(
                                                scale: proxScale,
                                                child: SizedBox(
                                                  width: 36,
                                                  height: 36,
                                                  child: Center(
                                                    child: ZiMobileIcon(
                                                      _tabs[i].$2,
                                                      size: 17,
                                                      color: i == highlighted
                                                          ? p.fg
                                                          : p.fgSecondary,
                                                    ),
                                                  ),
                                                ),
                                              );
                                            },
                                          ),
                                        ),
                                      ),
                                  ],
                                ),
                              ),
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }

  // ── 3D 抽屉内容（时间/项目分组、搜索、Inline 重命名、导出 Markdown） ──────────

}
