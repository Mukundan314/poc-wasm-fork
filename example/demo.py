import os
import sys
import json

# Real CPython frames and a Python heap, which must survive fork.
data = [i * i % 997 for i in range(10000)]
checksum = sum(data)
print("BEFORE", checksum, flush=True)

def descend(n):
    if n == 0:
        return os.fork()
    return descend(n - 1)

pid = descend(10) if sys.argv[1] == "fork" else -1
assert sum(data) == checksum
data[0] = 700 if pid == 0 else 300
print(json.dumps(dict(pid=pid, checksum=sum(data), first=data[0])), flush=True)
