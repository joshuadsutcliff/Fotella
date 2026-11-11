// dprof: read, assign or reset a display's ColorSync profile.
// usage: dprof show | dprof set <icc path> | dprof reset
import Foundation
import ColorSync
import CoreGraphics

let main = CGMainDisplayID()
guard let uuid = CGDisplayCreateUUIDFromDisplayID(main)?.takeRetainedValue() else {
    print("no display uuid")
    exit(2)
}
let cls = kColorSyncDisplayDeviceClass.takeUnretainedValue()
func show() {
    print("display id \(main) uuid \(CFUUIDCreateString(nil, uuid)!)")
    if let cs = CGDisplayCopyColorSpace(main) as CGColorSpace?, let name = cs.name {
        print("colour space name: \(name)")
    }
    if let cs = CGDisplayCopyColorSpace(main) as CGColorSpace?, let icc = cs.copyICCData() as Data? {
        print("colour space icc bytes: \(icc.count)")
    }
    if let info = ColorSyncDeviceCopyDeviceInfo(cls, uuid)?.takeRetainedValue() as? [String: Any] {
        for k in ["FactoryProfiles", "CustomProfiles", "DeviceDescription"] {
            print("\(k): \(String(describing: info[k]))")
        }
    }
}
let args = CommandLine.arguments
switch args.count > 1 ? args[1] : "show" {
case "show": show()
case "set":
    let url = URL(fileURLWithPath: args[2]) as CFURL
    let d: [String: Any] = [
        kColorSyncDeviceDefaultProfileID.takeUnretainedValue() as String: url,
        kColorSyncProfileUserScope.takeUnretainedValue() as String: kCFPreferencesCurrentUser as String,
    ]
    let ok = ColorSyncDeviceSetCustomProfiles(cls, uuid, d as CFDictionary)
    print("set \(args[2]): \(ok)")
    show()
case "reset":
    let d: [String: Any] = [
        kColorSyncDeviceDefaultProfileID.takeUnretainedValue() as String: kCFNull as Any,
        kColorSyncProfileUserScope.takeUnretainedValue() as String: kCFPreferencesCurrentUser as String,
    ]
    let ok = ColorSyncDeviceSetCustomProfiles(cls, uuid, d as CFDictionary)
    print("reset to factory: \(ok)")
    show()
default: print("usage")
exit(2)
}
