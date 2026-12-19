part of 'view_moments.dart';

extension _MomentsPostCardExt on _ZiViewMomentsState {
  Widget _buildPostCard(
    MomentPostView post,
    MobileAppState st,
    MobileNotifier notifier,
    ZiMobilePalette p,
  ) {
    final isReplying = _replyingPostId == post.id;
    final menuOpen = _menuPostId == post.id;
    final isLong = post.text.length > 105;
    final textExpanded = _expandedTextIds.contains(post.id);
    final replies = post.replies;
    final threadExpanded = _expandedThreadIds.contains(post.id);
    final visibleReplies = (!threadExpanded && replies.length > 3)
        ? replies.sublist(replies.length - 3)
        : replies;

    return Container(
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.fromLTRB(14, 13, 14, 13),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(
          color: isReplying ? p.borderStrong : p.borderSubtle,
          width: 0.75,
        ),
        
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Container(
                width: 34,
                height: 34,
                decoration: BoxDecoration(
                  color: st.localAvatarPreset == 'c2' ? p.surfaceSubtle : p.fg,
                  shape: BoxShape.circle,
                ),
                clipBehavior: Clip.antiAlias,
                child: st.localAvatarPreset == 'c2'
                    ? Image.asset(
                        'assets/images/c2-cutout.png',
                        cacheWidth: (34 * MediaQuery.devicePixelRatioOf(context))
                            .round()
                            .clamp(34, 128),
                        fit: BoxFit.cover,
                        alignment: const Alignment(0, -0.6),
                      )
                    : Center(
                        child: Text(
                          st.profile.nickname.isNotEmpty
                              ? st.profile.nickname.characters.first
                              : '我',
                          style: TextStyle(
                            fontSize: 12.5,
                            fontWeight: FontWeight.w700,
                            color: p.bg,
                          ),
                        ),
                      ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      st.profile.nickname.isNotEmpty
                          ? st.profile.nickname
                          : '我',
                      style: TextStyle(
                        fontSize: 13.8,
                        fontWeight: FontWeight.w700,
                        color: p.fg,
                      ),
                    ),
                    const SizedBox(height: 1),
                    Text(
                      ziRelativeTimeLabel(post.createdAtMs, hourStyle: true),
                      style: TextStyle(fontSize: 11.2, color: p.fgMuted),
                    ),
                  ],
                ),
              ),
              ZiSpringTap(
                onTap: () => _mutate(() => _menuPostId = menuOpen ? null : post.id),
                child: Container(
                  width: 28,
                  height: 28,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    color: menuOpen ? p.surfaceSubtle : const Color(0x00000000),
                  ),
                  child: Center(
                    child: ZiMobileIcon('dots-v', size: 14, color: p.fgMuted),
                  ),
                ),
              ),
            ],
          ),
          if (menuOpen)
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: ZiLiquidPopover(
                open: true,
                palette: p,
                auraIntensity: st.auraIntensity,
                padding: const EdgeInsets.all(5),
                borderRadius: BorderRadius.circular(16),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ziBuildPopoverOption(
                      p,
                      icon: 'tag',
                      label: '编辑分类标签',
                      onTap: () {
                        _inlineTagCtrl.clear();
                        _mutate(() {
                          _menuPostId = null;
                          _editingTagKey = 'post:${post.id}';
                        });
                        WidgetsBinding.instance.addPostFrameCallback((_) {
                          if (mounted) _inlineTagFocus.requestFocus();
                        });
                      },
                    ),
                    ziBuildPopoverOption(
                      p,
                      icon: 'note',
                      label: '转存到笔记',
                      onTap: () {
                        _mutate(() => _menuPostId = null);
                        unawaited(notifier.saveNote(
                          title: post.allTags.isNotEmpty
                              ? '${post.allTags.first} 摘录'
                              : '动态摘录',
                          body: post.text,
                          category: '灵感规则',
                          tags: post.allTags,
                          existingMedia: post.media,
                          replaceMedia: post.media.isNotEmpty,
                        ));
                        notifier.showToast('已原样转存到「笔记」');
                      },
                    ),
                    ziBuildPopoverOption(
                      p,
                      icon: 'arrow-ur',
                      label: '带去个人智能深聊',
                      onTap: () {
                        _mutate(() => _menuPostId = null);
                        notifier.deepChatFromItem(
                          sourceKind: 'moment',
                          body: post.text,
                          tags: post.allTags,
                          replies: post.replies,
                        );
                      },
                    ),
                    ziBuildPopoverOption(
                      p,
                      icon: 'copy',
                      label: '复制动态正文',
                      onTap: () {
                        _mutate(() => _menuPostId = null);
                        Clipboard.setData(ClipboardData(text: post.text));
                        notifier.showToast('已复制动态正文');
                      },
                    ),
                    ziBuildPopoverOption(
                      p,
                      icon: 'trash',
                      label: '删除这条动态',
                      danger: true,
                      onTap: () {
                        _mutate(() => _menuPostId = null);
                        unawaited(notifier.deletePost(post.id));
                        notifier.showToast('已删除该动态');
                      },
                    ),
                  ],
                ),
              ),
            ),
          if (post.text.isNotEmpty) ...[
            const SizedBox(height: 10),
            Text(
              post.text,
              maxLines: (isLong && !textExpanded) ? 4 : null,
              overflow: (isLong && !textExpanded)
                  ? TextOverflow.ellipsis
                  : TextOverflow.visible,
              style: TextStyle(fontSize: 14.2, height: 1.6, color: p.fg),
            ),
            if (isLong)
              GestureDetector(
                onTap: () => _mutate(() {
                  if (!textExpanded) {
                    _expandedTextIds.add(post.id);
                  } else {
                    _expandedTextIds.remove(post.id);
                  }
                }),
                child: Padding(
                  padding: const EdgeInsets.only(top: 4),
                  child: Text(
                    textExpanded ? '收起' : '展开全文',
                    style: TextStyle(
                      fontSize: 12,
                      fontWeight: FontWeight.w600,
                      color: p.effortHighText,
                    ),
                  ),
                ),
              ),
          ],
          if (post.media.isNotEmpty) ...[
            const SizedBox(height: 10),
            _buildMediaGallery(post.media, p),
          ],
          const SizedBox(height: 10),
          _buildCardTagsRow(
            ownerKind: 'post',
            itemId: post.id,
            corpusText: post.text,
            tags: post.allTags,
            st: st,
            notifier: notifier,
            p: p,
          ),
          const SizedBox(height: 10),
          Container(
            padding: const EdgeInsets.only(top: 6),
            decoration: BoxDecoration(
              border:
                  Border(top: BorderSide(color: p.borderSubtle, width: 0.5)),
            ),
            child: Row(
              children: [
                _HeartBurstButton(
                  liked: post.liked,
                  palette: p,
                  onTap: () {
                    if (!post.liked) ZiHaptics.light();
                    unawaited(notifier.togglePostLike(post.id));
                  },
                ),
                const SizedBox(width: 14),
                ZiSpringTap(
                  onTap: () {
                    _mutate(() {
                      _replyingPostId = isReplying ? null : post.id;
                      _replyCtrl.clear();
                    });
                    if (!isReplying) {
                      WidgetsBinding.instance.addPostFrameCallback((_) {
                        if (mounted) _replyFocus.requestFocus();
                      });
                    }
                  },
                  child: Row(
                    children: [
                      ZiMobileIcon('chat',
                          size: 15,
                          color: isReplying ? p.fg : p.fgMuted),
                      const SizedBox(width: 4),
                      Text(
                        post.replies.isEmpty ? '评论' : '${post.replies.length}',
                        style: TextStyle(
                          fontSize: 12,
                          color: isReplying ? p.fg : p.fgMuted,
                        ),
                      ),
                    ],
                  ),
                ),
                const Spacer(),
                if (!post.replies.any((r) => r.isAi) && st.isPaired) ...[
                  ZiSpringTap(
                    onTap: () => unawaited(notifier.reactMomentNow(post.id)),
                    child: Container(
                      padding: const EdgeInsets.symmetric(
                          horizontal: 9, vertical: 4),
                      decoration: BoxDecoration(
                        color: p.surfaceSubtle,
                        borderRadius: BorderRadius.circular(999),
                        border: Border.all(color: p.borderSoft, width: 0.6),
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          ZiMobileIcon('sparkle',
                              size: 11.5, color: p.fgSecondary),
                          const SizedBox(width: 3.5),
                          Text(
                            '邀 TA 来看',
                            style: TextStyle(
                              fontSize: 11.2,
                              fontWeight: FontWeight.w600,
                              color: p.fgSecondary,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                  const SizedBox(width: 6),
                ],
                ZiSpringTap(
                  onTap: () => notifier.deepChatFromItem(
                    sourceKind: 'moment',
                    body: post.text,
                    tags: post.allTags,
                    replies: post.replies,
                  ),
                  child: Container(
                    padding:
                        const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
                    decoration: BoxDecoration(
                      color: p.brandSoft,
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        ZiMobileIcon('arrow-ur', size: 12, color: p.brand),
                        const SizedBox(width: 4),
                        Text(
                          '深聊',
                          style: TextStyle(
                            fontSize: 11.6,
                            fontWeight: FontWeight.w600,
                            color: p.brand,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),
          if (replies.isNotEmpty || isReplying) ...[
            const SizedBox(height: 8),
            Container(
              padding: const EdgeInsets.only(top: 8),
              decoration: BoxDecoration(
                border:
                    Border(top: BorderSide(color: p.borderSubtle, width: 0.5)),
              ),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (!threadExpanded && replies.length > 3)
                    Padding(
                      padding: const EdgeInsets.only(left: 33, bottom: 6),
                      child: GestureDetector(
                        onTap: () =>
                            _mutate(() => _expandedThreadIds.add(post.id)),
                        child: Text(
                          '展开全部 ${replies.length} 条回复',
                          style: TextStyle(
                            fontSize: 11.8,
                            fontWeight: FontWeight.w600,
                            color: p.effortHighText,
                          ),
                        ),
                      ),
                    ),
                  if (visibleReplies.isNotEmpty)
                    _buildPostReplies(visibleReplies, st, p,
                        showTrailingLine: isReplying),
                  if (isReplying) ...[
                    if (visibleReplies.isNotEmpty) const SizedBox(height: 4),
                    Row(
                      children: [
                        Expanded(
                          child: Container(
                            decoration: BoxDecoration(
                              color: p.surfaceSubtle,
                              borderRadius: BorderRadius.circular(20),
                              border:
                                  Border.all(color: p.borderSoft, width: 0.75),
                            ),
                            child: ZiMobileEditableField(
                              palette: p,
                              controller: _replyCtrl,
                              focusNode: _replyFocus,
                              placeholder: '输入消息...',
                              placeholderStyle:
                                  TextStyle(fontSize: 13, color: p.fgMuted),
                              style: TextStyle(fontSize: 13.2, color: p.fg),
                              padding: const EdgeInsets.symmetric(
                                  horizontal: 12, vertical: 8),
                              onSubmitted: (v) {
                                final clean = v.trim();
                                if (clean.isEmpty) return;
                                _replyCtrl.clear();
                                _mutate(
                                    () => _expandedThreadIds.add(post.id));
                                unawaited(
                                    notifier.replyToPost(post.id, clean));
                                notifier.showToast('已发送');
                              },
                            ),
                          ),
                        ),
                        const SizedBox(width: 8),
                        ZiSpringTap(
                          onTap: () {
                            final t = _replyCtrl.text.trim();
                            if (t.isNotEmpty) {
                              _mutate(() => _expandedThreadIds.add(post.id));
                              unawaited(notifier.replyToPost(post.id, t));
                              notifier.showToast('已发送');
                            }
                            _mutate(() => _replyingPostId = null);
                          },
                          child: Container(
                            padding: const EdgeInsets.symmetric(
                                horizontal: 12, vertical: 8),
                            decoration: BoxDecoration(
                              color: p.fg,
                              borderRadius: BorderRadius.circular(999),
                            ),
                            child: Text('回复',
                                style: TextStyle(
                                    fontSize: 12.5,
                                    fontWeight: FontWeight.w600,
                                    color: p.bg)),
                          ),
                        ),
                      ],
                    ),
                  ],
                ],
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildPostReplies(
    List<MomentReplyView> replies,
    MobileAppState st,
    ZiMobilePalette p, {
    bool showTrailingLine = false,
  }) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var i = 0; i < replies.length; i++)
          Stack(
            children: [
              if (i < replies.length - 1 || showTrailingLine)
                Positioned(
                  left: 11.25,
                  top: 28,
                  bottom: 4,
                  width: 1.5,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: p.borderSoft,
                      borderRadius: BorderRadius.circular(1),
                    ),
                  ),
                ),
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(
                    width: 24,
                    child: Container(
                      width: 24,
                      height: 24,
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        color: replies[i].isAi
                            ? p.surfaceSubtle
                            : (st.localAvatarPreset == 'c2'
                                ? p.surfaceSubtle
                                : p.fg),
                        border: replies[i].isAi
                            ? Border.all(color: p.borderSoft, width: 0.5)
                            : null,
                      ),
                      clipBehavior: Clip.antiAlias,
                      child: (!replies[i].isAi &&
                              st.localAvatarPreset == 'c2')
                          ? Image.asset(
                              'assets/images/c2-cutout.png',
                              cacheWidth: (24 *
                                      MediaQuery.devicePixelRatioOf(context))
                                  .round()
                                  .clamp(24, 96),
                              fit: BoxFit.cover,
                              alignment: const Alignment(0, -0.6),
                            )
                          : Center(
                              child: Text(
                                () {
                                  final disp = (replies[i].isAi &&
                                          replies[i].authorName == 'ZiAgent' &&
                                          st.profile.companionName.trim().isNotEmpty)
                                      ? st.profile.companionName.trim()
                                      : replies[i].authorName;
                                  return disp.isNotEmpty ? disp.characters.first : 'Z';
                                }(),
                                style: TextStyle(
                                  fontSize: 10,
                                  fontWeight: FontWeight.w700,
                                  color: replies[i].isAi ? p.brand : p.bg,
                                ),
                              ),
                            ),
                    ),
                  ),
                  const SizedBox(width: 9),
                  Expanded(
                    child: Padding(
                      padding: EdgeInsets.only(
                          bottom: i < replies.length - 1 ? 10 : 2),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Text(
                                (replies[i].isAi &&
                                        replies[i].authorName == 'ZiAgent' &&
                                      st.profile.companionName.trim().isNotEmpty)
                                  ? st.profile.companionName.trim()
                                  : replies[i].authorName,
                              style: TextStyle(
                                fontSize: 11.5,
                                fontWeight: FontWeight.w600,
                                color: replies[i].isAi ? p.brand : p.fg,
                              ),
                            ),
                            const SizedBox(width: 6),
                            Text(
                              ziRelativeTimeLabel(replies[i].createdAtMs, hourStyle: true),
                              style:
                                  TextStyle(fontSize: 10.8, color: p.fgMuted),
                            ),
                          ],
                        ),
                        const SizedBox(height: 3),
                        Text(
                          replies[i].text,
                          style: TextStyle(
                            fontSize: 13,
                            height: 1.52,
                            color: p.fgSecondary,
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
            ],
          ),
      ],
    );
  }

}
