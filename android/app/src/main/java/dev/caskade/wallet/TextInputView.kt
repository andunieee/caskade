package dev.caskade.wallet

import android.content.Context
import android.text.InputType
import android.text.Selection
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import java.text.BreakIterator

/**
 * Where the soft keyboard types, for the Freya input that has the focus.
 *
 * NativeActivity's own view is no text editor, so Android gives the keyboard a fallback
 * connection that turns its text into key events: one per character when the virtual keyboard's
 * key map has it, and otherwise a single ACTION_MULTIPLE event holding the text, which the NDK
 * cannot read and winit drops. Accents, swiped words, suggestions and pasted text were lost that
 * way. This view is a text editor instead, and sends what the keyboard composes and commits to
 * Rust, which hands it to Freya as IME text. Keys the keyboard sends as key events (delete,
 * enter) still reach winit the usual way.
 *
 * The connection's own text only mirrors what the keyboard typed since the input got the focus,
 * so the keyboard sees what comes before the cursor, for its suggestions and automatic spaces.
 */
class TextInputView(context: Context) : View(context) {
    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor() = true

    // Freya and android-activity show and hide the keyboard for the decor view.
    override fun checkInputConnectionProxy(view: View?) = view === rootView

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT
        // The keyboard should not learn from what is typed in a wallet, recovery phrases included.
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        outAttrs.initialSelStart = 0
        outAttrs.initialSelEnd = 0
        return Connection()
    }

    /** Starts over with an empty text, for an input that just got the focus. Called from Rust. */
    fun restart() {
        post { context.getSystemService(InputMethodManager::class.java).restartInput(this) }
    }

    private inner class Connection : BaseInputConnection(this@TextInputView, true) {
        override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
            super.setComposingText(text, newCursorPosition)
            nativeOnPreedit(text.toString())
            return true
        }

        override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
            super.commitText(text, newCursorPosition)
            nativeOnCommit(text.toString())
            return true
        }

        override fun finishComposingText(): Boolean {
            val composing = composingText()
            super.finishComposingText()
            if (composing != null) nativeOnCommit(composing)
            return true
        }

        /** Makes text already committed before the cursor the composing text again. */
        override fun setComposingRegion(start: Int, end: Int): Boolean {
            val editable = editable ?: return false
            val from = minOf(start, end).coerceIn(0, editable.length)
            val to = maxOf(start, end).coerceIn(0, editable.length)
            // Freya's input only holds composing text at its cursor.
            if (composingText() != null || to != Selection.getSelectionEnd(editable)) return false
            super.setComposingRegion(from, to)
            val region = editable.substring(from, to)
            nativeOnDelete(characters(region))
            nativeOnPreedit(region)
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            val editable = editable ?: return false
            val cursor = Selection.getSelectionStart(editable).coerceAtLeast(0)
            val deleted = editable.substring(maxOf(0, cursor - beforeLength), cursor)
            super.deleteSurroundingText(beforeLength, afterLength)
            // Text the keyboard did not type itself can be deleted too, a code unit at a time.
            nativeOnDelete(if (deleted.isEmpty()) beforeLength else characters(deleted))
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            // The input deletes the character before its cursor, so the mirror does too.
            val editable = editable
            if (event.action == KeyEvent.ACTION_DOWN &&
                event.keyCode == KeyEvent.KEYCODE_DEL &&
                editable != null &&
                composingText() == null
            ) {
                val cursor = Selection.getSelectionStart(editable)
                if (cursor > 0) {
                    val iterator = BreakIterator.getCharacterInstance()
                    iterator.setText(editable.toString())
                    val start = iterator.preceding(cursor).coerceAtLeast(0)
                    editable.delete(start, cursor)
                }
            }
            return super.sendKeyEvent(event)
        }

        private fun composingText(): String? {
            val editable = editable ?: return null
            val start = BaseInputConnection.getComposingSpanStart(editable)
            val end = BaseInputConnection.getComposingSpanEnd(editable)
            if (start < 0 || end < 0 || start == end) return null
            return editable.substring(minOf(start, end), maxOf(start, end))
        }
    }

    /** How many characters, as a user sees them, `text` has: what Freya deletes one by one. */
    private fun characters(text: String): Int {
        val iterator = BreakIterator.getCharacterInstance()
        iterator.setText(text)
        var count = 0
        while (iterator.next() != BreakIterator.DONE) count++
        return count
    }

    private external fun nativeOnPreedit(text: String)

    private external fun nativeOnCommit(text: String)

    private external fun nativeOnDelete(count: Int)
}
