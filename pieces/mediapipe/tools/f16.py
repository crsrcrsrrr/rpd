"""Store an ONNX model's large float weights as float16 (with a Cast back to float), when
that loses nothing: MediaPipe's models are float16 to begin with.  Usage: f16.py in.onnx out.onnx"""
import sys, numpy as np, onnx
from onnx import numpy_helper, helper, TensorProto
m = onnx.load(sys.argv[1]); g = m.graph
new_init, casts, n, lossy = [], [], 0, 0
for t in g.initializer:
    a = numpy_helper.to_array(t)
    if a.dtype == np.float32 and a.size >= 256:
        h = a.astype(np.float16)
        if np.array_equal(h.astype(np.float32), a):
            name16 = t.name + "__f16"
            new_init.append(numpy_helper.from_array(h, name16))
            casts.append(helper.make_node("Cast", [name16], [t.name], to=TensorProto.FLOAT))
            n += 1
            continue
        lossy += 1
    new_init.append(t)
del g.initializer[:]; g.initializer.extend(new_init)
nodes = list(g.node); del g.node[:]; g.node.extend(casts + nodes)
onnx.save(m, sys.argv[2])
print(sys.argv[1].split('/')[-1], "f16:", n, "kept f32 (not exact):", lossy)
