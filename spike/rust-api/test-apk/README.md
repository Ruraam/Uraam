# Reversible apply test APK

- Package: `com.uraam.test.restorable`
- versionCode 1, versionName 1.0
- `AndroidManifest.xml` is committed; the signed APK is `uraam-test.apk`.
- No personal data, no permissions, no code (`android:hasCode="false"`).

It exists for one framed device test: install it, confirm it is active and
present in the full inventory with a valid APK path, apply one user-0
uninstall through URAAM, then restore it with
`pm install-existing --user 0 com.uraam.test.restorable`.

Build (local, no device):

```bash
aapt package -f -M AndroidManifest.xml -I android.jar -F unsigned.apk
zipalign -f 4 unsigned.apk aligned.apk
keytool -genkeypair -keystore test.p12 -storetype PKCS12 -alias test \
  -keyalg RSA -keysize 2048 -validity 10000 -storepass testpass \
  -keypass testpass -dname "CN=URAAM Test"
apksigner sign --ks test.p12 --ks-pass pass:testpass --out uraam-test.apk aligned.apk
```

`android.jar` came from Maven Central (`com.google.android:android:4.1.1.4`);
the test keystore is deliberately not committed.

Verification commands for the Go step (read-only first):

```bash
adb install -r uraam-test.apk
adb shell pm list packages -u --user 0 | grep com.uraam.test.restorable
adb shell pm list packages --user 0 | grep com.uraam.test.restorable
adb shell pm path --user 0 com.uraam.test.restorable
```
