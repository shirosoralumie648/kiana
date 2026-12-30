export type WorkTicketTarget = {
  scope: string;
  focusWorkTicket(taskId: string): void;
};

// A view focus can yield while the user selects another project. Keep the
// ticket action bound to the project that supplied the original tree item.
export async function focusWorkTicket(
  target: WorkTicketTarget,
  current: () => WorkTicketTarget | undefined,
  taskId: string,
  focusView: () => unknown,
  verify: () => Promise<boolean> = async () => true,
) {
  const scope = target.scope;
  await focusView();
  if (current() !== target || !(await verify()) || current() !== target || target.scope !== scope)
    return false;
  target.focusWorkTicket(taskId);
  return true;
}
