"""A tiny in-memory job queue."""


class Runner:
    def __init__(self):
        self.pending = []

    def submit(self, name: str) -> None:
        self.pending.append(name)

    def run_next(self, handler) -> bool:
        if not self.pending:
            return False
        name = self.pending.pop(0)
        try:
            handler(name)
        except Exception:
            return False
        return True
