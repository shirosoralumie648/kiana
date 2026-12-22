import * as vscode from 'vscode';

function terminalText(text: string) {
  return text.replace(/[^\P{Cc}\n\t]/gu, '').replace(/\n/g, '\r\n');
}

/** A display-only terminal. No process, shell, or input handler. */
export class ConversationTerminal {
  private readonly writer = new vscode.EventEmitter<string>();
  private instance: vscode.Terminal | undefined;
  private buffered = '';

  append(delta: string) {
    const clean = terminalText(delta);
    this.buffered = (this.buffered + clean).slice(-32000);
    if (this.instance) this.writer.fire(clean);
  }

  show() {
    if (!this.instance) {
      this.instance = vscode.window.createTerminal({
        name: 'Kiana · 只读输出',
        pty: {
          onDidWrite: this.writer.event,
          open: () => this.writer.fire(this.buffered),
          close: () => {
            this.instance = undefined;
          },
        },
      });
    }
    this.instance.show();
  }

  dispose() {
    this.instance?.dispose();
    this.writer.dispose();
  }
}
