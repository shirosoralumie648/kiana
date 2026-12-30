import * as vscode from 'vscode';
import { join } from 'node:path';
import { Host, HostError } from './host';
import type { Entry, RuleDiagnostic, RuleInfo, RuleList } from './host';
import type { Project } from './project';

const originName: Record<string, string> = { project: '项目', global: '全局', claude: 'Claude' };

type RulePick = vscode.QuickPickItem & {
  action: 'rule' | 'diagnostic' | 'refresh' | 'save';
  rule?: RuleInfo;
  diagnostic?: RuleDiagnostic;
};

export function projectHost(project: Project): Host | undefined {
  return (project as unknown as { host?: Host }).host;
}

export function ruleItems(list: RuleList): RulePick[] {
  const items: RulePick[] = list.rules.map(
    (rule): RulePick => ({
      label: rule.path,
      description: `${originName[rule.origin] ?? rule.origin} · ${rule.eager ? '开场加载' : '按路径'} · ${rule.bytes} 字节`,
      detail: rule.eager ? '没有 paths，开场加载' : `paths：${rule.patterns.join('，')}`,
      action: 'rule',
      rule,
    }),
  );
  for (const diagnostic of list.diagnostics) {
    items.push({
      label: `诊断：${diagnostic.file}${diagnostic.line ? ':' + diagnostic.line : ''}`,
      description: diagnostic.message,
      action: 'diagnostic',
      diagnostic,
    });
  }
  items.push({ label: '刷新', action: 'refresh' }, { label: '把这条要求存成规则', action: 'save' });
  return items;
}

async function openRule(rule: RuleInfo): Promise<void> {
  await vscode.window.showTextDocument(vscode.Uri.file(rule.path));
}

async function openDiagnostic(diagnostic: RuleDiagnostic): Promise<void> {
  const uri = vscode.Uri.file(diagnostic.file);
  if (!diagnostic.line || diagnostic.line < 1) {
    await vscode.window.showTextDocument(uri);
    return;
  }
  const line = diagnostic.line - 1;
  await vscode.window.showTextDocument(uri, { selection: new vscode.Range(line, 0, line, 0) });
}

export async function openRules(project: Project): Promise<void> {
  const host = projectHost(project);
  if (!host) {
    await vscode.window.showWarningMessage('Kiana 还没有连接 Host，连上之后再查看项目规则。');
    return;
  }
  let list = await host.rules();
  for (;;) {
    const pick = await vscode.window.showQuickPick(ruleItems(list), {
      title: '项目规则',
      placeHolder: `生效规则 ${list.rules.length} 条，诊断 ${list.diagnostics.length} 条`,
      matchOnDescription: true,
      matchOnDetail: true,
    });
    if (!pick) return;
    if (pick.action === 'rule' && pick.rule) {
      await openRule(pick.rule);
      return;
    }
    if (pick.action === 'diagnostic' && pick.diagnostic) {
      await openDiagnostic(pick.diagnostic);
      return;
    }
    if (pick.action === 'save') {
      await saveRuleFromConversation(project);
      return;
    }
    list = await host.rules();
  }
}

export function parseRulePaths(text: string): string[] {
  const paths: string[] = [];
  let current = '';
  let braceDepth = 0;
  let inCharClass = false;
  let charClassNeedsFirstLiteral = false;
  let charClassNegated = false;

  const pushCurrent = () => {
    const path = current.trim();
    if (path) paths.push(path);
    current = '';
    braceDepth = 0;
    inCharClass = false;
    charClassNeedsFirstLiteral = false;
    charClassNegated = false;
  };

  for (const character of text) {
    if (
      character === '\n' ||
      character === '，' ||
      (character === ',' && braceDepth === 0 && !inCharClass)
    ) {
      pushCurrent();
      continue;
    }
    if (inCharClass) {
      if (charClassNeedsFirstLiteral) {
        if (!charClassNegated && (character === '!' || character === '^')) {
          charClassNegated = true;
        } else {
          charClassNeedsFirstLiteral = false;
        }
      } else if (character === ']') {
        inCharClass = false;
      }
    } else if (character === '[') {
      inCharClass = true;
      charClassNeedsFirstLiteral = true;
      charClassNegated = false;
    } else if (character === '{') {
      braceDepth += 1;
    } else if (character === '}' && braceDepth > 0) {
      braceDepth -= 1;
    }
    current += character;
  }
  pushCurrent();
  return paths;
}

function messageText(content: Entry['message']['content']): string {
  if (typeof content === 'string') return content;
  if (!Array.isArray(content)) return '';
  return content.map((block) => block.text ?? '').join('');
}

async function defaultRuleContent(host: Host): Promise<string> {
  const editor = vscode.window.activeTextEditor;
  if (editor && !editor.selection.isEmpty) {
    const text = editor.document.getText(editor.selection).trim();
    if (text) return text;
  }
  try {
    const snapshot = await host.snapshot();
    const entries = await host.history(snapshot.session_id);
    for (let index = entries.length - 1; index >= 0; index--) {
      const entry = entries[index];
      if (entry.message.role === 'user') {
        const text = messageText(entry.message.content).trim();
        if (text) return text;
      }
    }
  } catch {
    // 读不到对话时让用户手填。
  }
  return '';
}

export function describeRuleError(error: unknown): string {
  if (error instanceof HostError) {
    if (error.code === 'E_WORKSPACE_UNTRUSTED') return '信任此工作区后才能保存项目规则。';
    if (error.code === 'E_RULE_EXISTS') return '已存在同名规则，请换一个名字。';
    if (error.code === 'E_INVALID_RULE_NAME')
      return '规则名不合法：只能是一个文件名，不能包含路径分隔符或 ..。';
    if (error.code === 'E_INVALID_RULE_PATH') return 'paths 里有不合法的匹配模式，请检查后重试。';
  }
  return error instanceof Error ? error.message : String(error);
}

export async function saveRuleFromConversation(project: Project): Promise<void> {
  const host = projectHost(project);
  if (!host) {
    await vscode.window.showWarningMessage('Kiana 还没有连接 Host，连上之后再保存规则。');
    return;
  }
  const initial = await defaultRuleContent(host);
  const content = await vscode.window.showInputBox({
    title: '把这条要求存成规则',
    prompt: '规则正文',
    value: initial,
    ignoreFocusOut: true,
  });
  if (content === undefined) return;
  const name = await vscode.window.showInputBox({
    title: '规则名',
    prompt: '存到 .kiana/rules/<规则名>.md',
    ignoreFocusOut: true,
    validateInput: (value) => (value.trim() ? undefined : '请填写规则名'),
  });
  if (name === undefined) return;
  const pathText = await vscode.window.showInputBox({
    title: '适用路径',
    prompt: 'paths，用逗号或换行分隔；花括号里的逗号保留；留空就是开场加载',
    ignoreFocusOut: true,
  });
  if (pathText === undefined) return;
  try {
    const saved = await host.saveRule({ name: name.trim(), content, paths: parseRulePaths(pathText) });
    await vscode.window.showInformationMessage(`已保存规则：${saved.path}`);
    await vscode.window.showTextDocument(vscode.Uri.file(join(host.root, ...saved.path.split('/'))));
    await openRules(project);
  } catch (error) {
    await vscode.window.showErrorMessage(describeRuleError(error));
  }
}
