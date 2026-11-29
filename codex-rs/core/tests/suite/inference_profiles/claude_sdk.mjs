import assert from 'node:assert/strict';

export function query({ prompt, options }) {
  assert.equal(options.model, 'claude-fable-5-2');
  assert.deepEqual(options.tools, []);
  assert.deepEqual(options.settingSources, []);
  assert.equal(options.env.DISABLE_AUTO_COMPACT, '1');
  const tools = options.mcpServers.codex?.instance;
  const calls = tools?.handlers.get('call');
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
        assert.ok(available.tools.some(({ name }) => name === 'update_plan'));
        const id = 'toolu_test_plan';
        const name = 'mcp__codex__update_plan';
        const input = { plan: [{ step: 'Validate the parked Claude turn', status: 'completed' }] };
        await options.hooks.PreToolUse[0].hooks[0]({
          hook_event_name: 'PreToolUse', tool_use_id: id, tool_name: name,
        });
        const pending = calls({ params: { name: 'update_plan', arguments: input } });
        yield {
          type: 'assistant',
          message: { content: [{ type: 'tool_use', id, name, input }] },
        };
        yield stream({ type: 'message_delta', delta: { stop_reason: 'tool_use' }, usage: toolUsage });
        yield stream({ type: 'message_stop' });
        // Only the original SDK iterator has this pending call. A new query cannot produce the success marker.
        assert.match((await pending).content[0].text, /Plan updated/);
        yield stream({ type: 'content_block_delta', delta: { type: 'text_delta', text: 'Codex updated the plan.' } });
        yield result('Codex updated the plan.');
      }
    },
  };
}
