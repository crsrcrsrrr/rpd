"""Replace a TFLite model's DENSIFY ops (sparse weights) with the dense constants they make."""
import sys, numpy as np, tensorflow as tf
from tensorflow.lite.tools import flatbuffer_utils as fu
from tensorflow.lite.python import schema_py_generated as S
src, dst = sys.argv[1], sys.argv[2]
it = tf.lite.Interpreter(model_path=src, experimental_preserve_all_tensors=True,
    experimental_op_resolver_type=tf.lite.experimental.OpResolverType.BUILTIN_WITHOUT_DEFAULT_DELEGATES)
it.allocate_tensors()
d = it.get_input_details()[0]
it.set_tensor(d['index'], np.zeros(d['shape'], np.float32)); it.invoke()
m = fu.read_model(src)
g = m.subgraphs[0]
DENSIFY = S.BuiltinOperator.DENSIFY
keep, n = [], 0
for op in g.operators:
    code = m.operatorCodes[op.opcodeIndex]
    bc = max(code.builtinCode, code.deprecatedBuiltinCode)
    if bc == DENSIFY:
        out = op.outputs[0]
        val = it.get_tensor(out)
        t = g.tensors[out]
        b = S.BufferT(); b.data = np.frombuffer(val.tobytes(), np.uint8)
        m.buffers.append(b); t.buffer = len(m.buffers) - 1; t.sparsity = None
        n += 1
    else:
        keep.append(op)
g.operators = keep
# the sparse inputs are now unused: drop their sparsity so converters can read them
for t in g.tensors:
    if t.sparsity is not None:
        t.sparsity = None; t.buffer = 0
fu.write_model(m, dst)
print("densified", n)
