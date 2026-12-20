import 'dart:convert';
import 'dart:io';

import 'package:test/test.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

void main() {
  test('trigger and retained share are independent in snapshots and deltas', () {
    for (final trigger in [59, 60, 78, 90, 95, 100, 120]) {
      for (final keep in [0, 1, 5, 8, 25, 40, 41]) {
        final fields = {'compaction_summary_percent': trigger, 'compaction_keep_percent': keep};
        final snap = SessionStateView.fromFullView(fields);
        final delta = SessionStateView.fromFullView({}).applyDelta(fields);
        for (final view in [snap, delta]) {
          expect(view.compactionSummaryPercent, trigger.clamp(60, 100));
          expect(view.compactionKeepPercent, keep.clamp(1, 40));
        }
      }
    }
  });

  test('SessionStateView snapshot + PROTOCOL-CONTRACT delta parity, O(1) item reuse & null clear', () {
    final contractFile = File('../../docs/generated/PROTOCOL-CONTRACT.json');
    final syncedFromContract = contractFile.existsSync()
        ? ((jsonDecode(contractFile.readAsStringSync()) as Map)['session_delta']['synced'] as List).cast<String>().toSet()
        : const <String>{};

    final snap = SessionStateView.fromFullView({
      'event_revision': 1,
      'session': {
        'session_id': 'ses_contract',
        'session_title': '初始会话',
        'model': 'configured/gemini-4-hydrogen-xhigh',
        'busy': true,
        'items': [
          {'kind': 'user', 'text': 'hello', 'message_id': 'u1', 'modes': ['plan']},
          {'kind': 'tool', 'call_id': 'c0', 'name': 'read', 'arguments': {'path': 'a.rs'}},
        ],
      },
    });
    final tok1 = snap.applyDelta({'partial_text': 'hel'});
    expect(identical(tok1.items, snap.items), isTrue);
    final tok2 = tok1.applyDelta({'partial_text_append': 'lo', 'partial_reasoning_append': 'step1'});
    expect((tok2.partialText, tok2.partialReasoningSummary, identical(tok2.items, snap.items)), ('hello', 'step1', true));

    final fullDelta = <String, Object?>{
      'active_tools': [{'kind': 'tool', 'call_id': 't_act', 'name': 'bash', 'arguments': {'command': 'echo 1'}}],
      'activity': {'label': '运行测试', 'waiting': true, 'active_count': 1, 'settled_tools': 2, 'failed_tools': 0},
      'agents': [{'agent_id': 'agt_1', 'name': 'worker', 'status': 'running', 'busy': true}],
      'busy': false,
      'cache_hit_percent': 97.5,
      'capabilities': [{'name': 'vcs', 'kind': 'tool'}],
      'compaction': {'status': 'done', 'cleared_outputs': 2, 'summaries': 1, 'last_freed_tokens': 8192},
      'compaction_keep_percent': 18,
      'compaction_summary_percent': 86,
      'configured_providers': [{'id': 'local_proxy', 'name': 'Local Proxy', 'protocol': 'anthropic', 'base_url': 'http://127.0.0.1:18080', 'has_api_key': true, 'api_key_source': 'secret'}],
      'context_breakdown': {'system': 3000, 'memory': 1000, 'tools': 2400, 'skills': 500, 'conversation': 5500, 'total': 12400},
      'context_limit': 300000,
      'context_limit_override': 250000,
      'context_tokens': 12400,
      'effort': 'high',
      'error': '400 Bad Request',
      'event_revision': 7,
      'explore_phase': 'synthesizing',
      'goal': {'id': 'goal_1', 'condition': '所有检查通过', 'status': 'satisfied', 'continuations': 1, 'max_continuations': 6},
      'items_offset': 0,
      'jobs': [{'job_id': 'job_1', 'command': 'cargo test', 'cwd': '/workspace/demo-project', 'status': 'running', 'elapsed_secs': 4}],
      'model': 'configured/claude-opus-4-6',
      'model_catalog': [{'id': 'configured/claude-opus-4-6', 'name': 'claude-opus-4-6', 'provider': 'local_proxy', 'context_window': 300000}],
      'model_reference': 'configured/claude-opus-4-6',
      'modes': ['Plan'],
      'outcome': '执行失败：400',
      'output_style': 'explanatory',
      'content_style': 'technical',
      'partial_reasoning_summary': 'done thinking',
      'partial_text': 'done reply',
      'pending_inputs': [{'id': 'pi_1', 'request_id': 'req_1', 'mode': 'steer', 'text': '顺便看下日志', 'image_count': 1, 'modes': ['plan'], 'created_ms': 1000}],
      'pending_question': {'batch_id': 'b1', 'agent_id': 'root', 'index': 0, 'total': 1, 'question': {'id': 'q1', 'header': '确认', 'question': '继续？', 'multi_select': false, 'options': [{'label': '是'}]}},
      'pinned_constraints': ['严禁破坏 DAG'],
      'planning_tools': [{'kind': 'tool', 'call_id': 't_plan', 'name': 'read', 'arguments': {'path': 'b.rs'}}],
      'preview_directive': {'seq': 3, 'kind': 'markdown', 'title': '报告', 'path': '/workspace/demo-project/REPORT.md'},
      'preview_directives': const [],
      'quality': {'verified': true, 'verification_passes': 1, 'tool_total': 3, 'tool_first_pass_ok': 3},
      'run': {'started_ms': 1700000000000},
      'run_item_start': 1,
      'session_title': '契约全字段验证',
      'session_tokens': 98765,
      'last_request_ms': 1700000001234,
      'shell_env': {'os': 'windows', 'arch': 'x86_64', 'default': {'kind': 'pwsh', 'program': 'pwsh.exe', 'label': 'PowerShell 7'}, 'available': []},
      'task_elapsed_secs': 9,
      'task_tokens': 4321,
      'todo': {'title': '校验清单', 'revision': 2, 'phases': [{'id': 'p1', 'label': '阶段一', 'steps': [{'id': 's1', 'title': '步一', 'status': 'completed'}]}]},
      'tokens_per_second': 142.5,
      'total_items': 2,
      'updated_items': [[1, {'kind': 'tool', 'call_id': 'c0', 'name': 'read', 'result': 'ok', 'elapsed_ms': 12}]],
      'appended_items': [{'kind': 'tool', 'name': 'edit', 'call_id': 'c1', 'changes': [{'path': r'\\?\D:\Projects\demo\src\main.rs', 'kind': 'modified', 'hunks': []}]}],
    };
    if (syncedFromContract.isNotEmpty) {
      expect(fullDelta.keys.toSet(), containsAll(syncedFromContract));
    }

    final next = tok2.applyDelta(fullDelta);
    expect((next.eventRevision, next.effort, next.busy, next.cacheHitPercent), (7, 'high', false, 97.5));
    expect(next.contentStyle, 'technical');
    expect((next.items[1].result, next.items.last.changes.single.path), ('ok', r'D:\Projects\demo\src\main.rs'));

    final cleared = next.applyDelta({
      'goal': null,
      'pending_question': null,
      'preview_directive': null,
      'context_limit_override': null,
      'outcome': null,
      'error': null,
    });
    expect([cleared.goal, cleared.pendingQuestion, cleared.previewDirective, cleared.contextLimitOverride, cleared.outcome, cleared.error], everyElement(isNull));
  });
}
