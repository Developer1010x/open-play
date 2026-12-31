package org.openplay.app.about

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.os.Bundle
import org.openplay.BuildConfig
import org.openplay.app.receive.links.AndroidLinks
import org.openplay.app.ui.Kit
import org.openplay.app.ui.TextStyle

/**
 * "About OpenPlay": a page to read, one card for each section of [AboutText].
 * It asks for nothing, starts nothing and uses no network. BACK returns.
 */
class AboutActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val kit = Kit(this)
        val column = kit.column()
        column.addView(kit.header(this, AboutText.TITLE))
        val sections = AboutText.sections(
            phone = BuildConfig.FLAVOR == "phone",
            version = BuildConfig.VERSION_NAME,
            filesSavedIn = AndroidLinks.exporter(this).where,
        )
        for (section in sections) {
            val card = kit.card()
            card.addView(kit.label(TextStyle.SECTION, section.heading))
            for (paragraph in section.paragraphs) kit.put(card, kit.label(TextStyle.BODY, paragraph))
            kit.put(column, card, 16)
        }
        setContentView(kit.page(column))
    }

    companion object {
        fun open(context: Context) = context.startActivity(Intent(context, AboutActivity::class.java))
    }
}
