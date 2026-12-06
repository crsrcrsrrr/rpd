# tf2onnx with TFLite's default delegates off (used by convert.sh)
import sys, tensorflow as tf
_I = tf.lite.Interpreter
class I(_I):
    def __init__(self, *a, **k):
        k['experimental_op_resolver_type'] = tf.lite.experimental.OpResolverType.BUILTIN_WITHOUT_DEFAULT_DELEGATES
        super().__init__(*a, **k)
tf.lite.Interpreter = I
from tf2onnx import convert
sys.argv = ['convert'] + sys.argv[1:]
convert.main()
