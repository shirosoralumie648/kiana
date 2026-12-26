import unittest

from form.handlers import submit
from form.validators import validate_email, validate_phone


class ValidatorsTest(unittest.TestCase):
    def test_email_message(self):
        self.assertEqual(validate_email("bad"), "请输入有效的邮箱地址")

    def test_phone_message(self):
        self.assertEqual(validate_phone("123"), "请输入有效的手机号")

    def test_submit(self):
        self.assertEqual(submit("bad", "123"), ["请输入有效的邮箱地址", "请输入有效的手机号"])


if __name__ == "__main__":
    unittest.main()
