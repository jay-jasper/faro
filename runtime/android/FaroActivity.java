package faro;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.os.Handler;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;

/** The app around a program with std/ui. C can call Java, but only Java can be an activity or a listener. */
public final class FaroActivity extends Activity {
    /** Stands behind a listener of any kind, and tells C what the listener hears. */
    static final class Listener implements InvocationHandler {
        private final long id;

        Listener(long id) {
            this.id = id;
        }

        @Override
        public Object invoke(Object proxy, Method method, Object[] args) throws Throwable {
            return method.getDeclaringClass() == Object.class ? method.invoke(this, args) : heard(id, method.getName(), args);
        }
    }

    static native Object heard(long id, String what, Object[] args);

    native void begin();

    @Override
    protected native void onActivityResult(int request, int result, Intent data);

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(null);
        System.loadLibrary("faro_app");
        new Handler(getMainLooper()).post(this::begin);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        System.exit(0);
    }
}
