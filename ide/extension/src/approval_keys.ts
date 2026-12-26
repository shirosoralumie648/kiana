// Keystrokes in the integrated approval terminal never grant on the first
// character. A card must be on screen past a short cooldown, an allow must be
// selected first and confirmed with Enter, and pasted text is ignored.

export const APPROVAL_INPUT_DELAY_MS = 400;

export type ApprovalAction = 'ignore' | 'arm' | 'allow' | 'deny';

export class ApprovalKeyGuard {
  private shownAt = 0;
  private armed = false;

  show(now: number): void {
    this.shownAt = now;
    this.armed = false;
  }

  input(data: string, now: number, canAllow: boolean): ApprovalAction {
    if (now - this.shownAt < APPROVAL_INPUT_DELAY_MS) return 'ignore';
    if (data === 'n' || data === 'N') {
      this.armed = false;
      return 'deny';
    }
    if ((data === 'y' || data === 'Y') && canAllow) {
      this.armed = true;
      return 'arm';
    }
    if (data === '\r' && this.armed && canAllow) {
      this.armed = false;
      return 'allow';
    }
    return 'ignore';
  }
}
