"""Report this process to the supervisor test, then wait without finishing."""

import json
import os
import sys
import time

sys.stdin.read()
print(json.dumps({"type": "text", "text": str(os.getpid())}), flush=True)
time.sleep(60)
