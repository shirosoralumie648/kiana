import {readFile,writeFile} from 'node:fs/promises';

const source = await readFile(new URL('../src/service/console_wire.rs',import.meta.url),'utf8');
const match = source.match(/#\[serde\(rename_all = "camelCase"\)\]\s+pub\(super\) struct (\w+) \{([^}]+)\}/u);
if (!match) throw new Error('Missing browser bootstrap serde contract');
const [, name, body] = match;
const map = {String:'string',u64:'number','Option<String>':'string|null'};
const fields = body.trim().split('\n').map(line => {
  const field = line.trim().match(/^pub (\w+): (\S+),$/u);
  if (!field || !Object.hasOwn(map,field[2])) throw new Error('Unmapped field: ' + line);
  return '  ' + field[1].replace(/_(\w)/gu, (_, value) => value.toUpperCase()) + ': ' + map[field[2]] + ';';
});
const requests = await readFile(new URL('../src/service/console_data.rs',import.meta.url),'utf8');
const devices = await readFile(new URL('../src/service/devices.rs',import.meta.url),'utf8');
const sql = requests.match(/const LOG_FIELDS: &str = "([^"]+)";/u)?.[1];
const requestFields = [...(sql ?? '').matchAll(/(?:^|,)\s*(?:CASE[^,]+?END AS |[a-z0-9_]+ AS )?([a-zA-Z][a-zA-Z0-9]*)(?=\s*(?:,|$))/gu)].map(row => row[1]);
const deviceProjection = devices.match(/fn presentation[\s\S]*?Ok\(json!\(\{([\s\S]*?)\}\)\)/u)?.[1];
const deviceFields = [...(deviceProjection ?? '').matchAll(/"([a-zA-Z]+)":/gu)].map(row => row[1]);
function projection(name, actual, fields) {
  if (actual.length !== Object.keys(fields).length || actual.some(field => !Object.hasOwn(fields,field))) {
    throw new Error(name + ' changed; update the generated boundary types: ' + actual.join(', '));
  }
  return 'export interface ' + name + ' {\n'
    + actual.map(field => '  ' + field + ': ' + fields[field] + ';').join('\n') + '\n}\n';
}
const nullable = 'number|null';
const requestType = projection('RequestRow',requestFields,{
  id:'string',model:'string',api:'string',deviceId:'string|null',apiKeyId:'string|null',source:'string',
  startedAt:'number',status:nullable,finish:'string',errorClass:'string|null',
  elapsedMs:nullable,firstOutputMs:nullable,streamed:nullable,admitted:'number',
  inputTokens:nullable,outputTokens:nullable,cacheReadTokens:nullable,cacheWriteTokens:nullable,
  cacheWrite5mTokens:nullable,cacheWrite1hTokens:nullable,
  reasoningTokens:nullable,costMicros:nullable,costEstimated:'number',searchRequested:'number',
  searchUses:nullable,searchCostMicros:nullable,priceVersion:'string|null'
});
const deviceType = projection('DeviceHistoryRow',deviceFields,{
  id:'string',name:'string',os:'string',online:'boolean',status:'"active"|"expired"|"revoked"',
  enrolledAt:'number',expiresAt:'number',lastSeenAt:nullable,revokedAt:nullable,
  expiresSoon:'boolean',ready:'boolean',readyReason:'string|null',canAccept:'boolean',
  ceiling:'{projects:string[],capabilities:string[],allowWrite:boolean,allowNetwork:boolean}'
});
const artifact = '// Generated from cloud/src/service/console_wire.rs. Run npm run console:types.\n'
  + 'export interface ' + name + ' {\n' + fields.join('\n') + '\n}\n' + requestType + deviceType;
const target = new URL('../web/console-contracts.d.ts',import.meta.url);
if (process.argv.includes('--check')) {
  if (artifact !== await readFile(target,'utf8')) throw new Error('Console interface types are out of date');
} else await writeFile(target,artifact);
