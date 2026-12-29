import json
from pathlib import Path
import kitwm as kit

sync_path = Path("/var/lib/bwliss-greeter/sync.json")
if sync_path.is_file():
    try:
        data = json.loads(sync_path.read_text(encoding="utf-8"))
        theme = data.get("cursorTheme")
        size = data.get("cursorSize")
        if isinstance(theme, str) and theme.strip():
            kit.cursor(theme=theme.strip(), size=int(round(float(size))) if size is not None else 24)
    except Exception:
        pass
