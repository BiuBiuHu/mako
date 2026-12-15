"""Harbor adapter for Mako: uploads a static `mako` binary and runs `mako run` headless.

Usage:
  harbor run -p datasets/terminal-bench --agent-import-path mako_agent:MakoAgent \
     --ak binary=/path/to/mako --ak config=/path/to/mako.toml ...
"""
import json
import os
import shlex
from pathlib import Path
from typing import override

from harbor.agents.base import BaseAgent
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext


class MakoAgent(BaseAgent):
    def __init__(self, *args, binary: str | None = None, config: str | None = None,
                 max_steps: int | str = 200, key_env: str = "ALIYUN_TOKEN_PLAN",
                 target_key_env: str = "MAKO_EVAL_API_KEY", **kwargs):
        super().__init__(*args, **kwargs)
        self.binary = Path(binary or os.environ.get("MAKO_BINARY", "mako"))
        self.config = Path(config or os.environ["MAKO_CONFIG"])
        self.max_steps = int(max_steps)
        self.key_env = key_env
        self.target_key_env = target_key_env

    @staticmethod
    @override
    def name() -> str:
        return "mako"

    @override
    def version(self) -> str | None:
        return os.environ.get("MAKO_VERSION", "dev")

    @override
    async def setup(self, environment: BaseEnvironment) -> None:
        await environment.upload_file(self.binary, "/usr/local/bin/mako")
        await environment.upload_file(self.config, "/etc/mako-eval.toml")
        await environment.exec("chmod 755 /usr/local/bin/mako && mkdir -p /logs/agent", user="root")

    @override
    async def run(self, instruction: str, environment: BaseEnvironment, context: AgentContext) -> None:
        key = os.environ.get(self.key_env)
        if not key:
            raise RuntimeError(f"{self.key_env} is not set on the host")
        # stdin prompt keeps the instruction out of argv / logs.
        (self.logs_dir / "instruction.md").write_text(instruction)
        await environment.upload_file(self.logs_dir / "instruction.md", "/tmp/mako-instruction.md")
        cmd = (
            "mako --config /etc/mako-eval.toml run --allow-write --allow-shell --json "
            f"--max-steps {self.max_steps} --session /logs/agent/session.json - "
            "< /tmp/mako-instruction.md > /logs/agent/mako.json 2> /logs/agent/mako.stderr; "
            "echo \"exit=$?\" >> /logs/agent/mako.stderr"
        )
        result = await environment.exec(f"bash -lc {shlex.quote(cmd)}",
                                        env={self.target_key_env: key})
        self._populate(environment, context)

    def _populate(self, environment, context: AgentContext) -> None:
        out = self.logs_dir / "mako.json"
        try:
            data = json.loads(out.read_text())
        except Exception:
            return
        usage = data.get("usage") or []
        if isinstance(usage, dict):
            usage = [usage]
        context.n_input_tokens = sum(u.get("prompt_tokens") or 0 for u in usage)
        context.n_output_tokens = sum(u.get("completion_tokens") or 0 for u in usage)
        context.n_cache_tokens = sum(
            ((u.get("prompt_tokens_details") or {}).get("cached_tokens") or 0) for u in usage)
        context.metadata = {"steps": data.get("steps"), "paused": data.get("paused")}
