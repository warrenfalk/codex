import { query } from '@anthropic-ai/claude-agent-sdk';
import { Server } from '@modelcontextprotocol/sdk/server/index.js';
import { CallToolRequestSchema, ListToolsRequestSchema } from '@modelcontextprotocol/sdk/types.js';
import { createHash } from 'node:crypto';
import { constants } from 'node:fs';
import { access } from 'node:fs/promises';
import { delimiter, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';

const toolPrefix = 'mcp__codex__';
const toolSearch = 'ToolSearch';
const send = (frame) => process.stdout.write(JSON.stringify(frame) + '\n');
const chunk = (delta, finish_reason, usage) =>
  send({ type: 'chunk', chunk: { choices: [{ index: 0, delta, finish_reason }], usage } });

function mcpName(namespace, name, alias) {
  const limit = 64 - toolPrefix.length;
  const label = namespace ? `${namespace}__${name}` : name;
  if (!namespace && label === alias && label.length <= limit) return label;
  const suffix = createHash('sha256').update(alias).digest('hex').slice(0, 16);
  return label.replace(/[^A-Za-z0-9_-]/g, '_').slice(0, limit - suffix.length - 1) + '_' + suffix;
}

async function claudeExecutable() {
  const configured = process.env.CODEX_CLAUDE_PATH;
  const names = process.platform === 'win32' ? ['claude.exe'] : ['claude'];
  const candidates = configured
    ? [configured]
    : (process.env.PATH ?? '').split(delimiter).filter(Boolean).flatMap((dir) => names.map((name) => resolve(dir, name)));
  for (const candidate of candidates) {
    try {
      await access(candidate, constants.X_OK);
      return resolve(candidate);
    } catch {
      // Continue searching PATH.
    }
  }
  throw new Error('Claude Code was not found. Install it and run claude auth login, or set CODEX_CLAUDE_PATH.');
}

function blocks(content) {
  if (typeof content === 'string') return [{ type: 'text', text: content || '(empty)' }];
  return content.map((part) => {
    if (part.type === 'text') return part;
    const url = part.image_url?.url;
    const image = /^data:(image\/(?:png|jpeg|gif|webp));base64,([A-Za-z0-9+/=]+)$/.exec(url ?? '');
    if (image) return { type: 'image', source: { type: 'base64', media_type: image[1], data: image[2] } };
    if (url && /^https?:\/\//.test(url)) return { type: 'image', source: { type: 'url', url } };
    throw new Error('Claude Agent received an unsupported image or content part.');
  });
}

function mcpResult(content) {
  return {
    content: blocks(content).map((block) => {
      if (block.type === 'text') return block;
      if (block.source.type === 'url') return { type: 'text', text: block.source.url };
      return { type: 'image', data: block.source.data, mimeType: block.source.media_type };
    }),
  };
}

function checkpoint(messages) {
  const previous = messages.findLastIndex((message) => message.role === 'assistant' || message.role === 'tool');
  const history = messages.slice(0, previous + 1).flatMap((message) => {
    const parts = message.content ? blocks(message.content) : [];
    const tools = message.tool_calls?.map((call) => ({
      type: 'text',
      text: JSON.stringify({ name: call.function.name, call_id: call.id, arguments: call.function.arguments }),
    })) ?? [];
    const role = message.role === 'tool' ? `tool result for ${message.tool_call_id}` : message.role;
    return [{ type: 'text', text: `Previously recorded ${role} message:` }, ...parts, ...tools];
  });
  const tail = messages.slice(previous + 1).flatMap((message) => {
    if (message.role === 'user') return blocks(message.content);
    return [{ type: 'text', text: 'Codex developer instructions:' }, ...blocks(message.content)];
  });
  if (history.length === 0) return tail;
  return [
    { type: 'text', text: 'The following is prior conversation history from Codex. Continue from the new messages after it.' },
    ...history,
    { type: 'text', text: 'End of prior conversation history.' },
    ...tail,
  ];
}

function fingerprint(message) {
  const { role, content, tool_calls, tool_call_id } = message;
  const calls = tool_calls?.map(({ id, function: tool }) => [id, tool.name, tool.arguments]) ?? [];
  return createHash('sha256').update(JSON.stringify([role, content ?? null, calls, tool_call_id])).digest('hex');
}

function usage(counts) {
  if (!counts) return undefined;
  const cached = counts.cache_read_input_tokens ?? 0;
  const input = (counts.input_tokens ?? 0) + (counts.cache_creation_input_tokens ?? 0) + cached;
  const output = counts.output_tokens ?? 0;
  return { prompt_tokens: input, completion_tokens: output, total_tokens: input + output,
    prompt_tokens_details: { cached_tokens: cached },
    completion_tokens_details: { reasoning_tokens: counts.output_tokens_details?.thinking_tokens ?? 0 } };
}

function toolBridge(definitions, nativeSearch) {
  const server = new Server({ name: 'codex', version: '1' }, { capabilities: { tools: {} } });
  const pending = new Map();
  const incoming = [];
  const names = new Set(definitions.map((tool) => tool.name));
  server.setRequestHandler(ListToolsRequestSchema, () => ({ tools: definitions }));
  server.setRequestHandler(CallToolRequestSchema, async ({ params }) => {
    const next = incoming.shift();
    if (!next || next.name !== params.name) throw new Error('Claude Agent tool call did not match its hook.');
    return pending.get(next.id).promise;
  });
  function expect(id) {
    if (!pending.has(id)) pending.set(id, Promise.withResolvers());
    return pending.get(id);
  }
  const before = async (input) => {
    if (nativeSearch && input.tool_name === toolSearch) return {};
    const name = input.tool_name.slice(toolPrefix.length);
    if (!input.tool_name.startsWith(toolPrefix) || !names.has(name)) {
      return { hookSpecificOutput: { hookEventName: 'PreToolUse', permissionDecision: 'deny' } };
    }
    expect(input.tool_use_id);
    incoming.push({ id: input.tool_use_id, name });
    return {};
  };
  return {
    server: { type: 'sdk', name: 'codex', instance: server },
    hooks: { PreToolUse: [{ hooks: [before] }] },
    settle(id, result) {
      // Claude can ask the MCP server for this result after the Responses step has finished.
      expect(id).resolve(result);
    },
    clear() {
      pending.clear();
      incoming.length = 0;
    },
  };
}

function promptQueue() {
  let resolver;
  const queued = [];
  return {
    push(message) {
      queued.push(message);
      resolver?.();
    },
    async *[Symbol.asyncIterator]() {
      while (true) {
        if (queued.length === 0) await new Promise((resolve) => { resolver = resolve; });
        yield queued.shift();
      }
    },
  };
}

async function openSession(chat, definitions, system, key) {
  const queue = promptQueue();
  const nativeSearch = definitions.some((tool) => !tool._meta['anthropic/alwaysLoad']);
  const bridge = toolBridge(definitions, nativeSearch);
  const builtins = nativeSearch ? [toolSearch] : [];
  const env = { ...process.env };
  for (const name of [
    'ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_BASE_URL', 'ANTHROPIC_CUSTOM_HEADERS',
    'CLAUDE_CODE_OAUTH_TOKEN', 'CLAUDE_CODE_USE_BEDROCK', 'CLAUDE_CODE_USE_VERTEX', 'CLAUDE_CODE_USE_FOUNDRY',
    'CLAUDE_CODE_USE_ANTHROPIC_AWS', 'CLAUDE_CODE_USE_ANTHROPIC_GCP', 'CLAUDE_CODE_SIMPLE', 'CLAUDE_CODE_ENTRYPOINT',
  ]) delete env[name];
  Object.assign(env, {
    CLAUDE_CODE_DISABLE_CLAUDE_MDS: '1',
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1',
    DISABLE_AUTO_COMPACT: '1',
    ENABLE_TOOL_SEARCH: nativeSearch ? 'true' : 'false',
    CLAUDE_CODE_DISABLE_NONSTREAMING_FALLBACK: '1',
    CLAUDE_CODE_DISABLE_REFUSAL_FALLBACK: '1',
  });
  const session = query({
    prompt: queue,
    options: {
      pathToClaudeCodeExecutable: await claudeExecutable(),
      env,
      model: chat.model,
      effort: chat.reasoning_effort,
      includePartialMessages: true,
      persistSession: false,
      settingSources: [],
      settings: { disableAllHooks: true },
      strictMcpConfig: true,
      tools: builtins,
      skills: [],
      thinking: { type: 'adaptive', display: 'summarized' },
      permissionMode: 'dontAsk',
      allowedTools: definitions.length > 0 ? [...builtins, 'mcp__codex__*'] : [],
      hooks: bridge.hooks,
      mcpServers: definitions.length > 0 ? { codex: bridge.server } : {},
      systemPrompt: { type: 'preset', preset: 'claude_code', append: system },
      verbatimPrompts: true,
      outputFormat: chat.response_format && { type: 'json_schema', schema: chat.response_format.json_schema.schema },
    },
  });
  try {
    const init = await session.initializationResult();
    const fable = chat.model === 'claude-fable-5-2';
    const minimumPatch = fable ? 321 : 248;
    const [major, minor, patch] = (init.claude_code_version ?? '').split(/[.-]/).map(Number);
    if (!(major > 2 || (major === 2 && (minor > 1 || (minor === 1 && patch >= minimumPatch))))) {
      const model = fable ? 'Fable 5.2' : 'Claude Agent';
      throw new Error(`${model} requires Claude Code 2.1.${minimumPatch} or later. Run claude update.`);
    }
    if (!init.account?.subscriptionType || init.account.tokenSource === 'none'
        || (init.account.apiKeySource && init.account.apiKeySource !== 'none')) {
      throw new Error('Claude Code needs a Claude subscription login. Run claude auth login in a terminal.');
    }
    if (definitions.length > 0 && !(await session.mcpServerStatus()).some(
      (status) => status.name === 'codex' && status.status === 'connected',
    )) throw new Error('Claude Code could not connect to the Codex tool server.');
    return { session, queue, bridge, key, history: [], waiting: [], iterator: session[Symbol.asyncIterator]() };
  } catch (error) {
    session.close();
    throw error;
  }
}

async function readStep(live, structured, originalNames) {
  const calls = new Map();
  let text = '';
  let counts;
  let stop;
  let assistantError;
  let rejectedLimit;
  while (true) {
    const { value: message, done } = await live.iterator.next();
    if (done) throw new Error('Claude Code stopped before finishing the turn.');
    if (message.parent_tool_use_id) continue;
    if (message.type === 'rate_limit_event') {
      rejectedLimit = message.rate_limit_info.status === 'rejected' ? message.rate_limit_info : undefined;
    }
    if (message.type === 'assistant') {
      if (message.error) {
        assistantError = {
          code: message.error,
          text: message.message.content.find((part) => part.type === 'text')?.text,
        };
        continue;
      }
      for (const part of message.message.content) {
        if (part.type === 'tool_use' && part.name.startsWith(toolPrefix)) {
          const alias = part.name.slice(toolPrefix.length);
          const name = originalNames.get(alias);
          if (!name) throw new Error('Claude requested a tool that Codex did not expose.');
          calls.set(part.id, {
            id: part.id, type: 'function',
            function: { name, arguments: JSON.stringify(part.input) },
          });
        }
      }
    }
    if (message.type === 'stream_event') {
      const event = message.event;
      if (event.type === 'message_start') counts = event.message.usage;
      if (event.type === 'message_delta') {
        counts = { ...counts, ...event.usage };
        stop = event.delta.stop_reason;
      }
      if (event.type === 'content_block_delta') {
        if (event.delta.type === 'text_delta' && !structured) {
          text += event.delta.text;
          chunk({ content: event.delta.text });
        }
        if (event.delta.type === 'thinking_delta') {
          chunk({ reasoning_content: event.delta.thinking });
        }
      }
      if (event.type === 'message_stop' && calls.size > 0) {
        if (stop !== 'tool_use') throw new Error('Claude stopped before completing its tool calls.');
        const tool_calls = [...calls.values()];
        chunk({ tool_calls: tool_calls.map((call, index) => ({ ...call, index })) }, 'tool_calls', usage(counts));
        return { text, tool_calls };
      }
    }
    if (message.type === 'result') {
      if (message.subtype !== 'success' || message.is_error || message.api_error_status >= 400) {
        const detail = message.errors?.join(' ') || message.result || assistantError?.text || message.subtype;
        const reset = rejectedLimit?.resetsAt && new Date(rejectedLimit.resetsAt * 1000).toISOString();
        const failure = detail.replaceAll('Please run /login', 'Run claude auth login in a terminal');
        const error = new Error(reset ? `${failure} Claude subscription limit resets at ${reset}.` : failure);
        if (/prompt is too long|context (?:window|length).*exceed/i.test(failure)) {
          error.code = 'context_length_exceeded';
        } else if (assistantError?.code === 'rate_limit' || message.api_error_status === 429) {
          error.code = 'rate_limit_exceeded';
        } else if (assistantError?.code === 'overloaded' || message.api_error_status === 529) {
          error.code = 'server_is_overloaded';
        }
        throw error;
      }
      if (structured) {
        if (message.structured_output === undefined) throw new Error('Claude Code did not return structured output.');
        text = JSON.stringify(message.structured_output);
        chunk({ content: text });
      } else if (!text && message.result) {
        text = message.result;
        chunk({ content: text });
      }
      chunk({}, stop === 'max_tokens' ? 'length' : stop === 'refusal' ? 'content_filter' : 'stop',
        usage(counts ?? message.usage));
      return { text, tool_calls: [] };
    }
  }
}

// Refresh during normal inference, independently of the TUI and its /status command.
const usageRefreshIntervalMs = 15 * 60 * 1000;
let nextUsageRefresh = 0;
let pendingUsage;

function publishUsage(report) {
  const limits = report?.rate_limits;
  if (!report?.rate_limits_available || !limits) return;

  const window = (limit, minutes) => {
    if (!Number.isFinite(limit?.utilization) || limit.utilization < 0) return undefined;
    const reset = typeof limit.resets_at === 'string' ? Date.parse(limit.resets_at) : NaN;
    return {
      used_percent: limit.utilization,
      window_minutes: minutes,
      reset_at: Number.isFinite(reset) ? Math.floor(reset / 1000) : undefined,
    };
  };
  const week = 7 * 24 * 60;
  const models = Array.isArray(limits.model_scoped) ? limits.model_scoped : [];
  const modelLimit = (name) => models.find(
    (limit) => typeof limit?.display_name === 'string' && limit.display_name.toLowerCase() === name,
  );
  for (const [name, primary, secondary] of [
    ['claude', window(limits.five_hour, 5 * 60), window(limits.seven_day, week)],
    ['claude_opus', undefined, window(limits.seven_day_opus ?? modelLimit('opus'), week)],
    ['claude_sonnet', undefined, window(limits.seven_day_sonnet ?? modelLimit('sonnet'), week)],
    ['claude_fable', undefined, window(modelLimit('fable'), week)],
    ['claude_usage_credits', limits.extra_usage?.is_enabled ? window(limits.extra_usage) : undefined],
  ]) {
    send({ type: 'rate_limits', limit_id: name, rate_limits: { primary, secondary } });
  }
}

let live;
async function respond({ chat, thread, toolNames, refreshUsage }) {
  const firstConversationItem = chat.messages.findIndex(({ role }) => role !== 'system' && role !== 'developer');
  const leadingInstructions = firstConversationItem === -1 ? chat.messages.length : firstConversationItem;
  const system = chat.messages.slice(0, leadingInstructions).map(({ content }) => content).join('\n\n');
  const messages = chat.messages.slice(leadingInstructions);
  const originalNames = new Map();
  const definitions = chat.tool_choice === 'none' ? [] : (chat.tools ?? []).map(({ function: tool }) => {
    const [namespace, label] = toolNames[tool.name];
    const name = mcpName(namespace, label, tool.name);
    if (originalNames.has(name)) throw new Error('Two Codex tools have the same Claude tool name.');
    originalNames.set(name, tool.name);
    return {
      name, description: tool.description, inputSchema: tool.parameters,
      annotations: { readOnlyHint: false },
      _meta: { 'anthropic/alwaysLoad': namespace === null },
    };
  });
  if (chat.tool_choice === 'required') throw new Error('Claude Agent does not support forced tool calls.');
  const key = createHash('sha256').update(JSON.stringify([
    thread, chat.model, chat.reasoning_effort, system, definitions, chat.response_format,
  ])).digest('hex');
  const history = messages.map(fingerprint);
  if (live && (live.key !== key || !live.history.every((hash, index) => hash === history[index]))) {
    // Codex owns history and may compact, roll back, or have used a different provider.
    live.session.close();
    live = undefined;
  }
  if (live?.waiting.length) {
    const tail = messages.slice(live.history.length);
    const results = new Map(tail.filter((message) => message.role === 'tool')
      .map((message) => [message.tool_call_id, mcpResult(message.content)]));
    if (results.size === live.waiting.length && live.waiting.every((id) => results.has(id))
        && tail.every(({ role }) => role === 'tool' || role === 'user' || role === 'developer')) {
      const steering = tail.filter((message) => message.role !== 'tool');
      if (steering.length > 0) live.queue.push(userMessage(checkpoint(steering)));
      for (const id of live.waiting) live.bridge.settle(id, results.get(id));
    } else {
      live.session.close();
      live = undefined;
    }
  } else if (live) {
    const tail = messages.slice(live.history.length);
    if (tail.some((message) => message.role === 'tool' || message.role === 'assistant')) {
      live.session.close();
      live = undefined;
    } else {
      live.bridge.clear();
      live.queue.push(userMessage(checkpoint(tail)));
    }
  }
  if (!live) {
    live = await openSession(chat, definitions, system, key);
    live.queue.push(userMessage(checkpoint(messages)));
  }
  const { session } = live;
  const loadUsage = session.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET;
  if (refreshUsage && !pendingUsage && typeof loadUsage === 'function' && Date.now() >= nextUsageRefresh) {
    nextUsageRefresh = Date.now() + usageRefreshIntervalMs;
    const refresh = { finished: false, report: undefined };
    const load = Promise.resolve().then(() => loadUsage.call(session, { skipBehaviors: true }));
    refresh.promise = Promise.race([load, delay(10_000, undefined, { ref: false })])
      .then((report) => { refresh.report = report; }, () => {})
      .finally(() => { refresh.finished = true; });
    pendingUsage = refresh;
  }
  const { text, tool_calls } = await readStep(live, Boolean(chat.response_format), originalNames);
  live.waiting = tool_calls.map(({ id }) => id);
  live.history = text || tool_calls.length
    ? [...history, fingerprint({ role: 'assistant', content: text || null, tool_calls })]
    : history;
  if (refreshUsage && pendingUsage) {
    if (!live.waiting.length && !pendingUsage.finished) {
      await Promise.race([pendingUsage.promise, delay(750, undefined, { ref: false })]);
    }
    if (pendingUsage.finished) {
      publishUsage(pendingUsage.report);
      pendingUsage = undefined;
    }
  }
  send({ type: 'done' });
}

function userMessage(content) {
  return { type: 'user', message: { role: 'user', content: content.length ? content : blocks('') }, parent_tool_use_id: null };
}

for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
  try {
    await respond(JSON.parse(line));
  } catch (error) {
    live?.session.close();
    live = undefined;
    send({
      type: 'error',
      message: error instanceof Error ? error.message : String(error),
      code: ['context_length_exceeded', 'rate_limit_exceeded', 'server_is_overloaded'].includes(error?.code)
        ? error.code : undefined,
    });
  }
}
live?.session.close();
