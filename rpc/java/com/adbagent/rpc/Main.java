package com.adbagent.rpc;

import android.app.ActivityManager;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Process;
import android.provider.Settings;
import android.view.inputmethod.InputMethodInfo;
import android.view.inputmethod.InputMethodManager;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.io.OutputStreamWriter;
import java.io.PrintWriter;
import java.lang.reflect.Constructor;
import java.lang.reflect.Method;
import java.util.HashMap;
import java.util.Iterator;
import java.util.List;
import java.util.Map;

public class Main {
    private static Context systemContext() throws Exception {
        Class<?> looper = Class.forName("android.os.Looper");
        Method prepareMain = looper.getDeclaredMethod("prepareMainLooper");
        prepareMain.setAccessible(true);
        prepareMain.invoke(null);
        Class<?> at = Class.forName("android.app.ActivityThread");
        Method systemMain = at.getDeclaredMethod("systemMain");
        systemMain.setAccessible(true);
        Object thread = systemMain.invoke(null);
        Method getSystemContext = at.getDeclaredMethod("getSystemContext");
        getSystemContext.setAccessible(true);
        Context base = (Context) getSystemContext.invoke(thread);
        try {
            java.lang.reflect.Field op = base.getClass().getDeclaredField("mOpPackageName");
            op.setAccessible(true);
            op.set(base, "com.android.shell");
        } catch (Throwable ignored) {
            // keep the original op package if the field is absent
        }
        return base;
    }

    private static JSONObject inputMethods(Context ctx) throws Exception {
        InputMethodManager imm =
                (InputMethodManager) ctx.getSystemService(Context.INPUT_METHOD_SERVICE);
        JSONObject result = new JSONObject();
        JSONArray all = new JSONArray();
        List<InputMethodInfo> list = imm.getInputMethodList();
        if (list != null) {
            for (InputMethodInfo info : list) {
                JSONObject item = new JSONObject();
                item.put("id", info.getId());
                item.put("package", info.getPackageName());
                item.put("service", info.getServiceName());
                all.put(item);
            }
        }
        JSONArray enabled = new JSONArray();
        List<InputMethodInfo> enabledList = imm.getEnabledInputMethodList();
        if (enabledList != null) {
            for (InputMethodInfo info : enabledList) {
                enabled.put(info.getId());
            }
        }
        result.put("all", all);
        result.put("enabled", enabled);
        result.put("count", all.length());
        return result;
    }

    private static JSONObject runningProcesses(Context ctx) throws Exception {
        ActivityManager am =
                (ActivityManager) ctx.getSystemService(Context.ACTIVITY_SERVICE);
        JSONObject result = new JSONObject();
        JSONArray arr = new JSONArray();
        List<ActivityManager.RunningAppProcessInfo> list = am.getRunningAppProcesses();
        int count = 0;
        if (list != null) {
            count = list.size();
            for (ActivityManager.RunningAppProcessInfo p : list) {
                if (arr.length() >= 60) {
                    break;
                }
                JSONObject item = new JSONObject();
                item.put("pid", p.pid);
                item.put("uid", p.uid);
                item.put("process", p.processName);
                item.put("importance", p.importance);
                arr.put(item);
            }
        }
        result.put("count", count);
        result.put("processes", arr);
        return result;
    }

    private static JSONObject packages(Context ctx) throws Exception {
        PackageManager pm = ctx.getPackageManager();
        JSONObject result = new JSONObject();
        JSONArray arr = new JSONArray();
        List<PackageInfo> list = pm.getInstalledPackages(0);
        int count = list == null ? 0 : list.size();
        if (list != null) {
            for (PackageInfo info : list) {
                if (arr.length() >= 80) {
                    break;
                }
                arr.put(info.packageName);
            }
        }
        result.put("count", count);
        result.put("packages", arr);
        return result;
    }

    private static ClipboardManager clipboard(Context ctx) throws Exception {
        ContextWrapper wrapper = new ContextWrapper(ctx) {
            @Override
            public String getOpPackageName() {
                return "com.android.shell";
            }

            @Override
            public String getPackageName() {
                return "com.android.shell";
            }
        };
        Constructor<ClipboardManager> ctor =
                ClipboardManager.class.getDeclaredConstructor(Context.class);
        ctor.setAccessible(true);
        return ctor.newInstance(wrapper);
    }

    private static Object clipboardService() throws Exception {
        Class<?> sm = Class.forName("android.os.ServiceManager");
        Object binder = sm.getMethod("getService", String.class).invoke(null, "clipboard");
        Class<?> stub = Class.forName("android.content.IClipboard$Stub");
        Method asInterface = stub.getMethod("asInterface", Class.forName("android.os.IBinder"));
        return asInterface.invoke(null, binder);
    }

    private static JSONObject clipboardSetBinder(String text) throws Exception {
        Object service = clipboardService();
        Method set = service.getClass().getMethod(
                "setPrimaryClip", ClipData.class, String.class, int.class);
        set.invoke(service, ClipData.newPlainText("adbagent", text), "com.android.shell", 0);
        JSONObject result = new JSONObject();
        result.put("text", text);
        result.put("set", true);
        result.put("via", "binder");
        return result;
    }

    private static JSONObject clipboardGetBinder() throws Exception {
        Object service = clipboardService();
        Method get = service.getClass().getMethod("getPrimaryClip", String.class, int.class);
        Object clipObj = get.invoke(service, "com.android.shell", 0);
        JSONObject result = new JSONObject();
        String text = null;
        if (clipObj instanceof ClipData) {
            ClipData clip = (ClipData) clipObj;
            if (clip.getItemCount() > 0) {
                CharSequence cs = clip.getItemAt(0).getText();
                text = cs == null ? null : cs.toString();
            }
        }
        result.put("has_clip", clipObj != null);
        result.put("text", text == null ? JSONObject.NULL : text);
        result.put("via", "binder");
        return result;
    }

    private static JSONObject clipboardSet(Context ctx, Map<String, String> params)
            throws Exception {
        String text = params.get("text");
        if (text == null) {
            throw new IllegalArgumentException("missing text=...");
        }
        try {
            return clipboardSetBinder(text);
        } catch (Throwable binderError) {
            ClipboardManager cm = clipboard(ctx);
            cm.setPrimaryClip(ClipData.newPlainText("adbagent", text));
            JSONObject result = new JSONObject();
            result.put("text", text);
            result.put("set", true);
            result.put("via", "context");
            return result;
        }
    }

    private static JSONObject clipboardGet(Context ctx) throws Exception {
        try {
            return clipboardGetBinder();
        } catch (Throwable binderError) {
            ClipboardManager cm = clipboard(ctx);
            JSONObject result = new JSONObject();
            if (!cm.hasPrimaryClip()) {
                result.put("has_clip", false);
                result.put("text", JSONObject.NULL);
                result.put("via", "context");
                return result;
            }
            ClipData clip = cm.getPrimaryClip();
            String text = null;
            if (clip != null && clip.getItemCount() > 0) {
                CharSequence cs = clip.getItemAt(0).getText();
                text = cs == null ? null : cs.toString();
            }
            result.put("has_clip", true);
            result.put("text", text == null ? JSONObject.NULL : text);
            result.put("via", "context");
            return result;
        }
    }

    private static JSONObject settingsGet(Context ctx, Map<String, String> params)
            throws Exception {
        String namespace = params.containsKey("namespace") ? params.get("namespace") : "global";
        String key = params.get("key");
        if (key == null) {
            throw new IllegalArgumentException("missing key=...");
        }
        String value;
        if ("system".equals(namespace)) {
            value = Settings.System.getString(ctx.getContentResolver(), key);
        } else if ("secure".equals(namespace)) {
            value = Settings.Secure.getString(ctx.getContentResolver(), key);
        } else {
            value = Settings.Global.getString(ctx.getContentResolver(), key);
        }
        JSONObject result = new JSONObject();
        result.put("namespace", namespace);
        result.put("key", key);
        result.put("value", value == null ? JSONObject.NULL : value);
        return result;
    }

    private static JSONObject settingsPut(Context ctx, Map<String, String> params)
            throws Exception {
        String namespace = params.containsKey("namespace") ? params.get("namespace") : "global";
        String key = params.get("key");
        String value = params.get("value");
        if (key == null || value == null) {
            throw new IllegalArgumentException("missing key=... or value=...");
        }
        JSONObject result = new JSONObject();
        result.put("namespace", namespace);
        result.put("key", key);
        result.put("value", value);
        try {
            boolean ok;
            if ("system".equals(namespace)) {
                ok = Settings.System.putString(ctx.getContentResolver(), key, value);
            } else if ("secure".equals(namespace)) {
                ok = Settings.Secure.putString(ctx.getContentResolver(), key, value);
            } else {
                ok = Settings.Global.putString(ctx.getContentResolver(), key, value);
            }
            result.put("ok", ok);
        } catch (Throwable t) {
            result.put("ok", false);
            result.put("blocked", true);
            result.put("error", t.getClass().getName() + ": " + String.valueOf(t.getMessage()));
        }
        return result;
    }

    private static JSONObject pingInfo() throws Exception {
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("uid", Process.myUid());
        out.put("sdk", Build.VERSION.SDK_INT);
        out.put("model", Build.MODEL);
        out.put("release", Build.VERSION.RELEASE);
        return out;
    }

    private static JSONObject clipboardRoundtrip() throws Exception {
        JSONObject before = clipboardGetBinder();
        boolean originalPresent = !before.isNull("text");
        String original = originalPresent ? before.optString("text", "") : null;
        String marker = "adbagent-probe-" + System.currentTimeMillis();
        clipboardSetBinder(marker);
        JSONObject after = clipboardGetBinder();
        String readback = after.isNull("text") ? null : after.optString("text", "");
        boolean matched = marker.equals(readback);
        boolean restored = false;
        if (originalPresent) {
            clipboardSetBinder(original);
            restored = true;
        }
        JSONObject result = new JSONObject();
        result.put("set", true);
        result.put("readback", readback == null ? JSONObject.NULL : readback);
        result.put("matched", matched);
        result.put("original_present", originalPresent);
        result.put("restored", restored);
        return result;
    }

    private static JSONObject dispatch(String method, Map<String, String> params, Context ctx)
            throws Exception {
        JSONObject out = new JSONObject();
        out.put("ok", true);
        out.put("method", method);
        out.put("uid", Process.myUid());
        if ("list".equals(method)) {
            JSONArray methods = new JSONArray();
            methods.put("ping");
            methods.put("input_methods");
            methods.put("running_processes");
            methods.put("packages");
            methods.put("clipboard_set");
            methods.put("clipboard_get");
            methods.put("settings_get");
            methods.put("settings_put");
            methods.put("batch");
            methods.put("clipboard_roundtrip");
            out.put("methods", methods);
        } else if ("ping".equals(method)) {
            out.put("sdk", Build.VERSION.SDK_INT);
            out.put("model", Build.MODEL);
            out.put("release", Build.VERSION.RELEASE);
        } else if ("input_methods".equals(method)) {
            out.put("result", inputMethods(ctx));
        } else if ("running_processes".equals(method)) {
            out.put("result", runningProcesses(ctx));
        } else if ("packages".equals(method)) {
            out.put("result", packages(ctx));
        } else if ("clipboard_set".equals(method)) {
            out.put("result", clipboardSet(ctx, params));
        } else if ("clipboard_get".equals(method)) {
            out.put("result", clipboardGet(ctx));
        } else if ("clipboard_roundtrip".equals(method)) {
            out.put("result", clipboardRoundtrip());
        } else if ("settings_get".equals(method)) {
            out.put("result", settingsGet(ctx, params));
        } else if ("settings_put".equals(method)) {
            out.put("result", settingsPut(ctx, params));
        } else if ("batch".equals(method)) {
            JSONObject results = new JSONObject();
            String list = params.containsKey("methods") ? params.get("methods") : "";
            for (String m : list.split(",")) {
                m = m.trim();
                if (m.isEmpty()) {
                    continue;
                }
                try {
                    if ("ping".equals(m)) {
                        results.put(m, pingInfo());
                    } else if ("input_methods".equals(m)) {
                        results.put(m, inputMethods(ctx));
                    } else if ("running_processes".equals(m)) {
                        results.put(m, runningProcesses(ctx));
                    } else if ("packages".equals(m)) {
                        results.put(m, packages(ctx));
                    } else if ("clipboard_get".equals(m)) {
                        results.put(m, clipboardGet(ctx));
                    } else if ("clipboard_roundtrip".equals(m)) {
                        results.put(m, clipboardRoundtrip());
                    } else if ("settings_get".equals(m)) {
                        Map<String, String> p = new HashMap<String, String>();
                        p.put("namespace", "global");
                        p.put("key", "adb_enabled");
                        results.put(m, settingsGet(ctx, p));
                    } else {
                        JSONObject err = new JSONObject();
                        err.put("ok", false);
                        err.put("error", "unknown batch method: " + m);
                        results.put(m, err);
                    }
                } catch (Throwable t) {
                    JSONObject err = new JSONObject();
                    err.put("ok", false);
                    err.put("error", t.getClass().getName() + ": " + String.valueOf(t.getMessage()));
                    results.put(m, err);
                }
            }
            out.put("results", results);
        } else {
            throw new IllegalArgumentException("unknown method: " + method);
        }
        return out;
    }

    private static void serve() throws Exception {
        Context ctx = systemContext();
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in, "UTF-8"));
        PrintWriter out = new PrintWriter(new OutputStreamWriter(System.out, "UTF-8"), true);
        String line;
        while ((line = in.readLine()) != null) {
            if (line.trim().isEmpty()) {
                continue;
            }
            int id = -1;
            JSONObject resp;
            try {
                JSONObject req = new JSONObject(line);
                id = req.optInt("id", -1);
                String method = req.optString("method", "");
                Map<String, String> params = new HashMap<String, String>();
                JSONObject paramsObj = req.optJSONObject("params");
                if (paramsObj != null) {
                    Iterator<String> it = paramsObj.keys();
                    while (it.hasNext()) {
                        String k = it.next();
                        params.put(k, paramsObj.optString(k, ""));
                    }
                }
                resp = dispatch(method, params, ctx);
                resp.put("id", id);
            } catch (Throwable t) {
                resp = new JSONObject();
                resp.put("id", id);
                resp.put("ok", false);
                resp.put("error", t.getClass().getName() + ": " + String.valueOf(t.getMessage()));
            }
            out.println(resp.toString());
            out.flush();
        }
    }

    public static void main(String[] args) {
        if (args.length > 0 && "serve".equals(args[0])) {
            try {
                serve();
            } catch (Throwable t) {
                t.printStackTrace(System.err);
                System.exit(1);
            }
            return;
        }
        JSONObject out = new JSONObject();
        try {
            String method = args.length > 0 ? args[0] : "list";
            Map<String, String> params = new HashMap<String, String>();
            for (int i = 1; i < args.length; i++) {
                int eq = args[i].indexOf('=');
                if (eq > 0) {
                    params.put(args[i].substring(0, eq), args[i].substring(eq + 1));
                }
            }
            Context ctx = null;
            if (!"list".equals(method) && !"ping".equals(method)) {
                ctx = systemContext();
            }
            out = dispatch(method, params, ctx);
        } catch (Throwable t) {
            try {
                out = new JSONObject();
                out.put("ok", false);
                out.put("uid", Process.myUid());
                out.put("error", t.getClass().getName() + ": " + String.valueOf(t.getMessage()));
                if (t.getCause() != null) {
                    out.put("cause", t.getCause().getClass().getName() + ": " + String.valueOf(t.getCause().getMessage()));
                }
                t.printStackTrace(System.err);
            } catch (Exception ignored) {
                // keep the error object minimal
            }
            System.out.println(out.toString());
            System.exit(1);
        }
        System.out.println(out.toString());
    }
}
