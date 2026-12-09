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
        assertEquals(
            Offset(0f, -42f),
            guard.onPostScroll(Offset.Zero, Offset(15f, -42f), NestedScrollSource.UserInput),
        )
        assertEquals(
            Offset(0f, -12f),
            guard.onPostScroll(Offset.Zero, Offset(-8f, -12f), NestedScrollSource.SideEffect),
        )
    }

    @Test
    fun passesDownwardDismissScrollThrough() {
        val guard = sheetBottomScrollGuard()
        assertEquals(
            Offset.Zero,
            guard.onPostScroll(Offset.Zero, Offset(0f, 36f), NestedScrollSource.UserInput),
        )
        assertEquals(
            Offset.Zero,
            guard.onPostScroll(Offset.Zero, Offset.Zero, NestedScrollSource.UserInput),
        )
    }

    @Test
    fun absorbsUpwardPostFlingOnly() = runBlocking {
        val guard = sheetBottomScrollGuard()
        assertEquals(
            Velocity(0f, -4200f),
            guard.onPostFling(Velocity.Zero, Velocity(120f, -4200f)),
        )
        assertEquals(
            Velocity.Zero,
            guard.onPostFling(Velocity.Zero, Velocity(0f, 2400f)),
        )
        assertEquals(
            Velocity.Zero,
            guard.onPostFling(Velocity.Zero, Velocity.Zero),
        )
    }

    @Test
    fun leavesPreScrollAndPreFlingUntouched() = runBlocking {
        val guard = sheetBottomScrollGuard()
        assertEquals(
            Offset.Zero,
            guard.onPreScroll(Offset(0f, -50f), NestedScrollSource.UserInput),
        )
        assertEquals(
            Velocity.Zero,
            guard.onPreFling(Velocity(0f, -3000f)),
        )
    }
}
