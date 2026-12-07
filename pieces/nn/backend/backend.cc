// rpd-nn backend: TorchScript models (RAVE, vschaos2, any nn~ model) through libtorch, behind
// a plain C interface, so the [nn~] piece can load it at run time (and load at all where
// libtorch isn't installed).  It follows nn~'s Backend (acids-ircam/nn_tilde): a model's
// methods each have `<method>_params` = [in_dim, in_ratio, out_dim, out_ratio]; a signal
// buffer of n samples goes in as [1, in_dim, n / in_ratio] (the last sample of each
// in_ratio), and comes out as [1, out_dim, n / out_ratio], each value held out_ratio samples.

#include <torch/script.h>
#include <torch/torch.h>

#include <cstring>
#include <mutex>
#include <string>
#include <vector>

namespace {

struct Model {
    torch::jit::script::Module m;
    std::mutex lock;
};

void put(char *buf, int len, const std::string &s) {
    if (!buf || len <= 0) return;
    int n = std::min<int>(len - 1, s.size());
    std::memcpy(buf, s.data(), n);
    buf[n] = 0;
}

bool has_method(Model *p, const std::string &name) {
    return p->m.find_method(name).has_value();
}

std::vector<int64_t> params(Model *p, const std::string &method) {
    std::vector<int64_t> v;
    try {
        auto name = method + "_params";
        if (!p->m.hasattr(name)) return v;
        auto a = p->m.attr(name);
        // a list of ints (nn_tilde's scripting) or a tensor (older RAVE exports)
        if (a.isTensor()) {
            auto t = a.toTensor().flatten().to(torch::kLong).contiguous();
            for (int64_t i = 0; i < t.numel(); i++) v.push_back(t.data_ptr<int64_t>()[i]);
        } else {
            for (const auto &x : a.toList()) v.push_back(x.get().toInt());
        }
    } catch (...) {
        v.clear();
    }
    return v;
}

std::string show(const c10::IValue &v) {
    if (v.isBool()) return v.toBool() ? "1" : "0";
    if (v.isInt()) return std::to_string(v.toInt());
    if (v.isDouble()) {
        char b[64];
        snprintf(b, sizeof b, "%g", v.toDouble());
        return b;
    }
    if (v.isString()) return v.toStringRef();
    if (v.isTuple() || v.isList()) {
        std::string s;
        auto items = v.isTuple() ? v.toTupleRef().elements().vec() : v.toList().vec();
        for (const auto &x : items) {
            if (!s.empty()) s += " ";
            s += show(x);
        }
        return s;
    }
    if (v.isNone()) return "none";
    if (v.isTensor()) {
        auto t = v.toTensor().flatten().to(torch::kFloat).contiguous();
        std::string s;
        auto n = std::min<int64_t>(t.numel(), 64);
        for (int64_t i = 0; i < n; i++) {
            char b[32];
            snprintf(b, sizeof b, "%g", t.data_ptr<float>()[i]);
            if (!s.empty()) s += " ";
            s += b;
        }
        return s;
    }
    return "?";
}

}  // namespace

extern "C" {

// Load a model (NULL and the reason in err if it can't).
void *nnb_load(const char *path, char *err, int errlen) {
    try {
        torch::jit::getProfilingMode() = false;
        c10::InferenceMode guard;
        auto p = new Model;
        p->m = torch::jit::load(path);
        p->m.eval();
        return p;
    } catch (const std::exception &e) {
        std::string s = e.what();
        // torch's messages run on with a C++ backtrace: the first line says it
        auto nl = s.find('\n');
        put(err, errlen, nl == std::string::npos ? s : s.substr(0, nl));
    } catch (...) {
        put(err, errlen, "unknown error");
    }
    return nullptr;
}

void nnb_free(void *p) { delete static_cast<Model *>(p); }

void nnb_threads(int n) {
    if (n > 0) torch::set_num_threads(n);
}

// The model's methods that have params, one per line.
int nnb_methods(void *vp, char *buf, int len) {
    auto p = static_cast<Model *>(vp);
    std::string s;
    for (const auto &m : p->m.get_methods()) {
        if (params(p, m.name()).size() == 4) s += m.name() + "\n";
    }
    put(buf, len, s);
    return s.size();
}

// in_dim, in_ratio, out_dim, out_ratio of a method; 0 if it has none.
int nnb_params(void *vp, const char *method, int *out) {
    auto v = params(static_cast<Model *>(vp), method);
    if (v.size() != 4 || !has_method(static_cast<Model *>(vp), method)) return 0;
    for (int i = 0; i < 4; i++) out[i] = v[i];
    return 1;
}

// The settable attributes, one per line.
int nnb_attributes(void *vp, char *buf, int len) {
    auto p = static_cast<Model *>(vp);
    std::string s;
    try {
        if (has_method(p, "get_attributes")) {
            auto l = p->m.get_method("get_attributes")(std::vector<c10::IValue>{});
            for (const auto &x : l.toList().vec()) s += x.toStringRef() + "\n";
        } else {
            for (const auto &m : p->m.get_methods()) {
                auto n = m.name();
                if (n.rfind("set_", 0) == 0 && has_method(p, "get_" + n.substr(4))) s += n.substr(4) + "\n";
            }
        }
    } catch (...) {
    }
    put(buf, len, s);
    return s.size();
}

// An attribute's value as text (from get_<name>); 0 if there's no such attribute.
int nnb_get(void *vp, const char *name, char *buf, int len) {
    auto p = static_cast<Model *>(vp);
    std::string g = std::string("get_") + name;
    try {
        if (!has_method(p, g)) return 0;
        std::lock_guard<std::mutex> l(p->lock);
        put(buf, len, show(p->m.get_method(g)(std::vector<c10::IValue>{})));
        return 1;
    } catch (const std::exception &e) {
        put(buf, len, e.what());
        return 0;
    }
}

// Set an attribute: set_<name>(args), each argument converted to the type the method
// declares.  1 = done, 0 = not (the reason in err).
int nnb_set(void *vp, const char *name, int argc, const char **argv, char *err, int errlen) {
    auto p = static_cast<Model *>(vp);
    std::string sname = std::string("set_") + name;
    try {
        auto mo = p->m.find_method(sname);
        if (!mo) {
            put(err, errlen, std::string("no attribute ") + name);
            return 0;
        }
        const auto &schema = mo->function().getSchema();
        // the schema's first argument is self
        const auto &as = schema.arguments();
        std::vector<c10::IValue> in;
        size_t k = 0;
        for (size_t i = 1; i < as.size(); i++) {
            auto t = as[i].type();
            auto kind = t->kind();
            if (kind == c10::TypeKind::ListType || kind == c10::TypeKind::TupleType) {
                // the rest of the arguments as a list (of numbers, or of text)
                auto el = kind == c10::TypeKind::ListType ? t->expectRef<c10::ListType>().getElementType()
                                                          : t->containedTypes()[0];
                if (el->kind() == c10::TypeKind::IntType) {
                    std::vector<int64_t> v;
                    for (; (int)k < argc; k++) v.push_back(std::stoll(argv[k]));
                    in.push_back(v);
                } else if (el->kind() == c10::TypeKind::FloatType) {
                    std::vector<double> v;
                    for (; (int)k < argc; k++) v.push_back(std::stod(argv[k]));
                    in.push_back(v);
                } else {
                    c10::List<std::string> v;
                    for (; (int)k < argc; k++) v.push_back(argv[k]);
                    in.push_back(v);
                }
                continue;
            }
            if ((int)k >= argc) {
                if (as[i].default_value()) {
                    in.push_back(*as[i].default_value());
                    continue;
                }
                put(err, errlen, std::string(name) + ": too few arguments");
                return 0;
            }
            std::string a = argv[k++];
            switch (kind) {
            case c10::TypeKind::BoolType: in.push_back(a != "0" && a != "false"); break;
            case c10::TypeKind::IntType: in.push_back((int64_t)std::stod(a)); break;
            case c10::TypeKind::FloatType: in.push_back(std::stod(a)); break;
            default: in.push_back(a); break;
            }
        }
        std::lock_guard<std::mutex> l(p->lock);
        auto r = mo.value()(in);
        if (r.isInt() && r.toInt() != 0) {
            put(err, errlen, std::string(name) + ": the model refused it (" + std::to_string(r.toInt()) + ")");
            return 0;
        }
        return 1;
    } catch (const std::exception &e) {
        std::string s = e.what();
        auto nl = s.find('\n');
        put(err, errlen, nl == std::string::npos ? s : s.substr(0, nl));
        return 0;
    }
}

// Run a method on n samples: in is in_dim channels of n, out gets out_dim channels of n.
// 1 = done, 0 = not (the reason in err).
int nnb_perform(void *vp, const char *method, const float *in, float *out, int n, char *err, int errlen) {
    auto p = static_cast<Model *>(vp);
    int pr[4];
    if (!nnb_params(vp, method, pr)) {
        put(err, errlen, std::string("no method ") + method);
        return 0;
    }
    int in_dim = pr[0], in_ratio = pr[1], out_dim = pr[2], out_ratio = pr[3];
    if (in_ratio < 1 || out_ratio < 1 || n % in_ratio || n % out_ratio) {
        put(err, errlen, "the buffer isn't a multiple of the model's ratios");
        return 0;
    }
    try {
        c10::InferenceMode guard;
        auto x = torch::from_blob(const_cast<float *>(in), {in_dim, 1, n / in_ratio, in_ratio}, torch::kFloat);
        x = x.select(-1, in_ratio - 1).permute({1, 0, 2}).contiguous();
        at::Tensor y;
        {
            std::lock_guard<std::mutex> l(p->lock);
            y = p->m.get_method(method)(std::vector<c10::IValue>{x}).toTensor();
        }
        y = y.to(torch::kCPU).to(torch::kFloat);
        if (y.dim() != 3 || y.size(0) != 1 || y.size(1) != out_dim || y.size(2) * out_ratio != n) {
            put(err, errlen, "the model's output has an unexpected shape");
            return 0;
        }
        y = y.repeat_interleave(out_ratio, 2).contiguous();
        std::memcpy(out, y.data_ptr<float>(), sizeof(float) * out_dim * n);
        return 1;
    } catch (const std::exception &e) {
        std::string s = e.what();
        auto nl = s.find('\n');
        put(err, errlen, nl == std::string::npos ? s : s.substr(0, nl));
        return 0;
    }
}

}  // extern "C"
