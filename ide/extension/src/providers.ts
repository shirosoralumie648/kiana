// The Host owns models.json. Project only the values needed by the form,
// even if a future Host adds request headers or other private metadata.
export type Provider = {
  id: string;
  label: string;
  baseUrl: string | null;
  api: string | null;
  hasCredential: boolean;
  discoverModels: boolean;
  configured: boolean;
};
export type Model = {
  provider: string;
  id: string;
  displayName: string;
  api: string;
  modelType: string;
  configured: boolean;
  contextWindow?: number;
  maxOutputTokens?: number;
  reasoning: boolean;
};
export type Catalog = { providers: Provider[]; models: Model[] };

export function publicCatalog(data: Catalog, selected: string) {
  const providers = data.providers.map(
    ({ id, label, api, baseUrl, configured, hasCredential, discoverModels }) => ({
      id,
      label,
      api,
      baseUrl,
      configured,
      hasCredential,
      discoverModels,
    }),
  );
  const models = data.models
    .filter((m) => m.modelType === 'chat' && m.provider === selected)
    .map(({ id, displayName, api, contextWindow, maxOutputTokens, reasoning, configured }) => ({
      id,
      displayName,
      api,
      contextWindow,
      maxOutputTokens,
      reasoning,
      configured,
    }));
  return { providers, models };
}

type Form = Record<string, unknown>;
function plain(raw: unknown, limit: number, required = true) {
  if (
    typeof raw !== 'string' ||
    /[\x00-\x1f\x7f]/.test(raw) ||
    raw.length > limit ||
    (required && !raw.trim())
  )
    throw new Error('invalid field');
  return raw.trim();
}
export function providerId(raw: unknown) {
  const id = plain(raw, 128);
  if (!/^[\w][\w.+-]*$/.test(id) || ['__proto__', 'prototype', 'constructor'].includes(id))
    throw new Error('invalid provider id');
  return id;
}
function protocol(raw: unknown) {
  const api = plain(raw, 100);
  if (!/^[\w][\w.-]*$/.test(api)) throw new Error('invalid api');
  return api;
}

export function providerPatch(m: Form, previous?: Provider) {
  const name = plain(m.name, 200);
  const baseUrl = plain(m.baseUrl, 2048);
  const url = new URL(baseUrl);
  if (
    !['http:', 'https:'].includes(url.protocol) ||
    url.username ||
    url.password ||
    url.hash ||
    url.search ||
    /[?#\\]/.test(baseUrl)
  )
    throw new Error('invalid endpoint');
  if (typeof m.discover !== 'boolean') throw new Error('invalid discovery option');
  const patch: Form = { name, api: protocol(m.api), discoverModels: m.discover };
  // The displayed URL may have had credentials/query parameters stripped.
  // Preserve the original string on edits to unrelated fields.
  if (baseUrl !== previous?.baseUrl) patch.baseUrl = baseUrl;
  if (m.auth === 'keep' && previous && !patch.baseUrl) return patch;
  if (m.auth === 'none') return { ...patch, apiKey: null, auth: { kind: 'none' } };
  if (m.auth === 'env') {
    const variable = plain(m.secret, 256);
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(variable)) throw new Error('invalid variable');
    return { ...patch, apiKey: null, auth: { kind: 'env', var: variable } };
  }
  const secret = plain(m.secret, 8192);
  // A leading ! invokes a command in legacy config. Never allow this form
  // to author command or environment substitutions via a pasted API key.
  if (m.auth !== 'key' || /^[!$]/.test(secret)) throw new Error('invalid credentials');
  return { ...patch, auth: null, apiKey: secret };
}

export function modelPatch(m: Form, previous?: Model) {
  const id = plain(m.model, 512);
  const changes: Form = {};
  if (!previous) changes.mode = 'define';
  else if (id !== previous.id) throw new Error('stale model');
  const label = plain(m.label, 250, false);
  if (label !== (previous?.displayName ?? '')) changes.displayName = label || null;
  if (m.api !== (previous?.api ?? '')) changes.api = m.api === '' ? null : protocol(m.api);
  for (const key of ['contextWindow', 'maxOutputTokens'] as const) {
    const raw = m[key];
    if (raw === previous?.[key] || (raw === null && !previous?.[key])) continue;
    if (
      raw !== null &&
      (typeof raw !== 'number' || !Number.isSafeInteger(raw) || raw < 1 || raw > 2147483647)
    )
      throw new Error('invalid model limit');
    changes[key] = raw;
  }
  if (m.reasoning !== null && typeof m.reasoning !== 'boolean') throw new Error('invalid reasoning');
  if (m.reasoning !== (previous?.reasoning ?? null)) changes.reasoning = m.reasoning;
  // Only touched fields override remote defaults. Keep pricing, request
  // parameters and any other metadata in the existing user document.
  return { models: { [id]: changes } };
}
