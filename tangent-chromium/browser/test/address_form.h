// Copyright 2026 The Tangent Authors
#ifndef TANGENT_BROWSER_TEST_ADDRESS_FORM_H_
#define TANGENT_BROWSER_TEST_ADDRESS_FORM_H_

#include "chrome/browser/autofill/personal_data_manager_factory.h"
#include "chrome/browser/ui/autofill/address_bubbles_controller.h"
#include "components/autofill/core/browser/data_manager/addresses/address_data_manager.h"
#include "components/autofill/core/browser/data_manager/personal_data_manager.h"
#include "content/public/test/browser_test_utils.h"
#include "content/public/test/test_navigation_observer.h"
#include "tangent/browser/test/chrome_control_test.h"

namespace tangent::presentation_test {
inline void SubmitShipping(content::WebContents* page,
                           const std::string& street,
                           const std::string& phone) {
  ASSERT_TRUE(content::ExecJs(page, R"(
    document.body.innerHTML = `<form action="/title1.html">
      <label>Name<input autocomplete="name" name="name"></label>
      <label>Street<input autocomplete="address-line1" name="street"></label>
      <label>City<input autocomplete="address-level2" name="city"></label>
      <label>State<input autocomplete="address-level1" name="state"></label>
      <label>ZIP<input autocomplete="postal-code" name="zip"></label>
      <label>Email<input autocomplete="email" name="email"></label>
      <label>Phone<input autocomplete="tel" name="phone"></label>
      <button>Ship</button></form>`;
  )"));
  control_test::Frames(400);
  ASSERT_TRUE(content::ExecJs(page, content::JsReplace(R"(
    const values = ['Mira Example', $1, 'Portland', 'OR', '97205',
                    'mira@example.test', $2];
    document.querySelectorAll('input').forEach((input, i) => {
      input.focus();
      document.execCommand('insertText', false, values[i]);
    });
  )",
                                                       street, phone)));
  content::TestNavigationObserver submitted(page);
  ASSERT_TRUE(
      content::ExecJs(page, "document.querySelector('button').click()"));
  submitted.Wait();
  ASSERT_TRUE(submitted.last_navigation_succeeded());
}
}  // namespace tangent::presentation_test
#endif  // TANGENT_BROWSER_TEST_ADDRESS_FORM_H_
