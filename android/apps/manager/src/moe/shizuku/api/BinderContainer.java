package moe.shizuku.api;

import android.os.IBinder;
import android.os.Parcel;
import android.os.Parcelable;

/**
 * (Manager copy, for no-root mode: docs/NOROOT.md. A client app normally has this class from the Shizuku API library.)
 * Wire-compatible stand-in for the Shizuku API's {@code moe.shizuku.api.BinderContainer}
 * (RikkaApps/Shizuku-API, MIT). The binder handed to a client app's ShizukuProvider travels in a
 * Bundle as a Parcelable, and the Bundle records the Parcelable's class name: the client app
 * unparcels it with its own copy of this class, so the name and the layout (one strong binder)
 * must match exactly. This is a protocol identifier, not Shizuku branding; Rhizome does not
 * claim to be the Shizuku app (docs/SHIZUKU.md "Names on the wire").
 */
public final class BinderContainer implements Parcelable {
    public final IBinder binder;

    public BinderContainer(IBinder binder) {
        this.binder = binder;
    }

    private BinderContainer(Parcel in) {
        this.binder = in.readStrongBinder();
    }

    @Override
    public int describeContents() {
        return 0;
    }

    @Override
    public void writeToParcel(Parcel dest, int flags) {
        dest.writeStrongBinder(binder);
    }

    public static final Creator<BinderContainer> CREATOR = new Creator<BinderContainer>() {
        @Override
        public BinderContainer createFromParcel(Parcel source) {
            return new BinderContainer(source);
        }

        @Override
        public BinderContainer[] newArray(int size) {
            return new BinderContainer[size];
        }
    };
}
