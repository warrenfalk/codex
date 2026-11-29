import assert from 'node:assert/strict';

export function query({ prompt, options }) {
  assert.equal(options.model, 'claude-fable-5-2');
  assert.deepEqual(options.settingSources, []);
  assert.equal(options.env.DISABLE_AUTO_COMPACT, '1');
  const tools = options.mcpServers.codex?.instance;
  const calls = tools?.handlers.get('call');
  assert.deepEqual(options.tools, tools ? ['ToolSearch'] : []);
  assert.equal(options.env.ENABLE_TOOL_SEARCH, tools ? 'true' : 'false');
  const usage = { input_tokens: 3, output_tokens: 1, cache_read_input_tokens: 5 };
  // Reproduce the context usage reported at a tool boundary in a real Claude turn.
  const toolUsage = { input_tokens: 6_000, output_tokens: 221, cache_read_input_tokens: 284_000 };
  const stream = (event) => ({ type: 'stream_event', event });
  const result = (result) => ({ type: 'result', subtype: 'success', result, usage });
  return {
    initializationResult: async () => ({
      claude_code_version: '2.1.321',
      account: { subscriptionType: 'Claude Pro' },
    }),
    mcpServerStatus: async () => [{ name: 'codex', status: 'connected' }],
    async usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET(options) {
      assert.ok(tools, 'side requests must not refresh account usage');
      assert.deepEqual(options, { skipBehaviors: true });
      return {
        rate_limits_available: true,
        rate_limits: {
          five_hour: { utilization: 32.5, resets_at: '2026-11-30T01:00:00Z' },
          seven_day: { utilization: 61, resets_at: '2026-12-03T01:00:00Z' },
          model_scoped: [{ display_name: 'Fable', utilization: 16, resets_at: null }],
          extra_usage: { is_enabled: true, utilization: 12 },
        },
      };
    },
    close() {},
    async *[Symbol.asyncIterator]() {
      for await (const user of prompt) {
        const text = user.message.content.map((block) => block.text).join(' ');
        if (!tools) {
          assert.match(text, /CLAUDE_TEST_FIRST_TURN/);
          yield stream({ type: 'content_block_delta', delta: { type: 'text_delta', text: 'CLAUDE_TEST_COMPACTED' } });
          yield result('CLAUDE_TEST_COMPACTED');
          continue;
        }
        if (text.includes('CLAUDE_TEST_FOLLOW_UP')) {
          assert.match(text, /CLAUDE_TEST_COMPACTED/);
          yield stream({ type: 'content_block_delta', delta: { type: 'text_delta', text: 'Read the compacted history.' } });
          yield result('Read the compacted history.');
          continue;
        }
        assert.match(text, /CLAUDE_TEST_FIRST_TURN/);
        const available = tools.handlers.get('list')();
        assert.equal(available.tools.find(({ name }) => name === 'update_plan')._meta['anthropic/alwaysLoad'], true);
        const deferred = available.tools.find(({ name }) => name.startsWith('catalog__lookup_item_'));
        assert.equal(deferred._meta['anthropic/alwaysLoad'], false);
        assert.ok(options.allowedTools.includes('ToolSearch'));
        const before = options.hooks.PreToolUse[0].hooks[0];
        assert.deepEqual(await before({
          hook_event_name: 'PreToolUse', tool_use_id: 'toolu_search', tool_name: 'ToolSearch',
        }), {});
        assert.equal((await before({
          hook_event_name: 'PreToolUse', tool_use_id: 'toolu_bash', tool_name: 'Bash',
        })).hookSpecificOutput.permissionDecision, 'deny');
        yield {
          type: 'assistant',
          message: { content: [{ type: 'tool_use', id: 'toolu_search', name: 'ToolSearch', input: { query: deferred.name } }] },
        };
        yield stream({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage });
        yield stream({ type: 'message_stop' });
        const id = 'toolu_test_lookup';
        const name = 'mcp__codex__' + deferred.name;
        const input = { item: 'wrench' };
        await before({
          hook_event_name: 'PreToolUse', tool_use_id: id, tool_name: name,
        });
        const pending = calls({ params: { name: deferred.name, arguments: input } });
        yield {
          type: 'assistant',
          message: { content: [{ type: 'tool_use', id, name, input }] },
        };
        yield stream({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: toolUsage });
        yield stream({ type: 'message_stop' });
        // Only the original SDK iterator has this pending call. A new query cannot produce the success marker.
        assert.match((await pending).content[0].text, /Found the wrench/);
        yield stream({ type: 'content_block_delta', delta: { type: 'text_delta', text: 'Codex found the item.' } });
        yield result('Codex found the item.');
      }
    },
  };
}
