import Testing
import UIKit
import YapCore

/// The keyboard maps UIKit's content types through their raw values, so those must match.
struct FieldTraitsTests {
    @Test func contentTypesMatchUIKit() {
        #expect(FieldTraits.ContentType.password.rawValue == UITextContentType.password.rawValue)
        #expect(FieldTraits.ContentType.newPassword.rawValue == UITextContentType.newPassword.rawValue)
        #expect(FieldTraits.ContentType.oneTimeCode.rawValue == UITextContentType.oneTimeCode.rawValue)
        #expect(FieldTraits.ContentType.username.rawValue == UITextContentType.username.rawValue)
        #expect(FieldTraits.ContentType.email.rawValue == UITextContentType.emailAddress.rawValue)
        #expect(FieldTraits.ContentType.url.rawValue == UITextContentType.URL.rawValue)
    }
}
