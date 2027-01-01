import sys,threading,time
from spul_probe import _clock
import collections
import time as T
c=collections.Counter(); over=[]
def run():
    while not over: pass
t=threading.Thread(target=run);t.start()
for _ in range(300): c[bool(_clock._system.runnable([t.native_id]))]+=1; time.sleep(.001)
b=T.perf_counter()
for _ in range(20): bool(_clock._system.runnable([t.native_id]))
print(c, "ms each", (T.perf_counter()-b)*50)
over.append(1)
e=threading.Event(); w=threading.Thread(target=e.wait); w.start(); time.sleep(.1)
print("one that waits:", collections.Counter(bool(_clock._system.runnable([w.native_id])) for _ in range(50))); e.set()
