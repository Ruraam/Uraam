# Fixtures

`real-inventory-anonymized.txt` is the `pm list packages --user 0` output of a
real Android 16 S24+ (`package:android` kept, every other package renamed to
`com.example.appNNNN`, order preserved). No serial, property or identifiable
package name is stored. It exercises the single-segment case that motivated
the inventory grammar fix.
