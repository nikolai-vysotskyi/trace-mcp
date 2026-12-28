"""Copied into tests/template_tests/filter_tests/ after the agent has finished. The agent never sees it."""

from django.template.defaultfilters import mask
from django.test import SimpleTestCase
from django.utils.safestring import mark_safe

from ..utils import setup


class MaskTests(SimpleTestCase):
    @setup({"t": "{{ a|mask:4 }}"})
    def test_keeps_last_characters(self):
        self.assertEqual(self.engine.render_to_string("t", {"a": "1234567890"}), "******7890")

    @setup({"t": "{{ a|mask:2 }}"})
    def test_escapes_unsafe_input(self):
        self.assertEqual(self.engine.render_to_string("t", {"a": "abc<>"}), "***&lt;&gt;")

    @setup({"t": "{{ a|mask:2 }}"})
    def test_keeps_safe_input_safe(self):
        self.assertEqual(self.engine.render_to_string("t", {"a": mark_safe("abc<>")}), "***<>")

    def test_short_value_is_fully_masked(self):
        self.assertEqual(mask("abc", 4), "***")
        self.assertEqual(mask("abcd", 4), "****")

    def test_zero_masks_everything(self):
        self.assertEqual(mask("abc", 0), "***")

    def test_non_string_input(self):
        self.assertEqual(mask(12345, "2"), "***45")

    def test_invalid_argument_returns_value_unchanged(self):
        self.assertEqual(mask("abc", "x"), "abc")
        self.assertEqual(mask("abc", -1), "abc")
