// Shared by one-shot Pi operations. Load only the SDK located by the Rust host,
// never a module, extension or configuration from the workspace being discussed.
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

export function readInput() {
  const value = JSON.parse(readFileSync(0, 'utf8'));
  if (!value || typeof value !== 'object') throw new Error('Invalid helper request');
  return value;
}

export async function loadSdk() {
  const entry = process.env.NABLA_PI_CODING_AGENT_ENTRY;
  if (!entry) throw new Error('Missing Pi SDK entry');
  return import(pathToFileURL(entry).href);
}

export async function resolveModel({ ModelRuntime }, { authPath, modelsPath, provider, modelId }) {
  if (!provider || !modelId || provider.startsWith('acp:')) throw new Error('Invalid Pi model');
  const runtime = await ModelRuntime.create({ authPath, modelsPath, allowModelNetwork: false });
  const model = runtime.getModel(provider, modelId);
  if (!model) throw new Error('Unavailable Pi model');
  return { runtime, model };
}
