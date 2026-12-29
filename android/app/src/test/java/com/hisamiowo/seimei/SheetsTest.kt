package com.hisamiowo.seimei

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.unit.Velocity
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Test

class SheetsTest {
    @Test
    fun absorbsUpwardBottomOverscroll() {
        val guard = sheetBottomScrollGuard()
        checkTable(
            listOf(
                Offset(15f, -42f) to Offset(0f, -42f),
                Offset(-8f, -12f) to Offset(0f, -12f),
            )
        ) {
            guard.onPostScroll(Offset.Zero, it, NestedScrollSource.UserInput)
        }
    }

    @Test
    fun passesDownwardDismissScrollThrough() {
        val guard = sheetBottomScrollGuard()
        checkTable(listOf(Offset(0f, 36f) to Offset.Zero, Offset.Zero to Offset.Zero)) {
            guard.onPostScroll(Offset.Zero, it, NestedScrollSource.UserInput)
        }
    }

    @Test
    fun absorbsUpwardPostFlingOnly() = runBlocking {
        val guard = sheetBottomScrollGuard()
        assertEquals(Velocity(0f, -4200f), guard.onPostFling(Velocity.Zero, Velocity(120f, -4200f)))
        for ((avail, want) in
            listOf(Velocity(0f, 2400f) to Velocity.Zero, Velocity.Zero to Velocity.Zero)) {
            assertEquals(want, guard.onPostFling(Velocity.Zero, avail))
        }
    }

    @Test
    fun leavesPreScrollAndPreFlingUntouched() = runBlocking {
        val guard = sheetBottomScrollGuard()
        assertEquals(Offset.Zero, guard.onPreScroll(Offset(0f, -50f), NestedScrollSource.UserInput))
        assertEquals(Velocity.Zero, guard.onPreFling(Velocity(0f, -3000f)))
    }
}
