import sys, time, wave
from freefall.audio import local_speech as ls
w = wave.open(sys.argv[1]); pcm = w.readframes(w.getnframes()); secs = w.getnframes() / w.getframerate(); print("audio %.1fs rate %d, RATE const %s" % (secs, w.getframerate(), ls.RATE))
t = time.perf_counter(); ls.preload("parakeet:v3"); print("load %.2fs" % (time.perf_counter() - t))
for i in range(3):
    t = time.perf_counter(); text = ls._run("parakeet:v3", pcm, w.getframerate()); d = time.perf_counter() - t
    print("run %d: %.2fs (%.0fx real time) -> %r" % (i, d, secs / d, text))
