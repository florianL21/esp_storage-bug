#![no_std]
#![no_main]
#![deny(
    clippy::mem_forget,
    reason = "mem::forget is generally not safe to do with esp_hal types, especially those \
    holding buffers for the duration of a data transfer."
)]
#![feature(type_alias_impl_trait)]
#![feature(impl_trait_in_assoc_type)]

use core::ptr::addr_of_mut;
use embassy_executor::{Spawner};
use embassy_net::{Runner, StackResources};
use embassy_time::{Duration, Timer};
use esp_backtrace as _;
use esp_hal::system::{CpuControl, Stack};
use esp_hal::{clock::CpuClock, timer::timg::TimerGroup};
use esp_hal_embassy::Executor;
use esp_storage::FlashStorage;
use esp_wifi::wifi::WifiDevice;
use log::{info, warn};
use static_cell::make_static;
use embedded_storage::nor_flash::NorFlash;
use esp_bootloader_esp_idf::partitions::{self, FlashRegion};

extern crate alloc;

esp_bootloader_esp_idf::esp_app_desc!();


#[esp_hal_embassy::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger_from_env();

    let config = esp_hal::Config::default()
        .with_cpu_clock(CpuClock::max());
    let peripherals = esp_hal::init(config);

    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_hal_embassy::init(timg0.timer1);
    let mut cpu_control = CpuControl::new(peripherals.CPU_CTRL);

    info!("Embassy initialized!");

    let flash = make_static!(FlashStorage::new());
    let pt_mem = make_static!([0u8; partitions::PARTITION_TABLE_MAX_LEN]);
    let pt = partitions::read_partition_table(flash, pt_mem).unwrap();
    let fat = make_static!(pt
        .find_partition(partitions::PartitionType::Data(
            partitions::DataPartitionSubType::LittleFs,
        ))
        .expect("Failed to search for partitions")
        .expect("Could not find a data:littlefs partition"));
    let fat_partition = fat.as_embedded_storage(flash);

    spawner.must_spawn(flash_task(fat_partition));

    static mut APP_CORE_STACK: Stack<4096> = Stack::new();
    let _guard = cpu_control
        .start_app_core(unsafe { &mut *addr_of_mut!(APP_CORE_STACK) }, move || {
            info!("Core 1 spawning tasks");

            let lp_executor = make_static!(Executor::new());
            lp_executor.run(|spawner| {
                // Commenting this out will make the flash erase succeed
                spawner
                    .spawn(dummy_loop())
                    .ok();
            });
        })
        .unwrap();

    // WIFI init
    esp_alloc::heap_allocator!(size: 72 * 1024);
    let mut rng = esp_hal::rng::Rng::new(peripherals.RNG);
    let timer1 = TimerGroup::new(peripherals.TIMG1);
    let esp_wifi_ctrl = &*make_static!(
        esp_wifi::init(timer1.timer0, rng).expect("Failed to initialize WIFI/BLE controller")
    );
    let (controller, interfaces) = esp_wifi::wifi::new(esp_wifi_ctrl, peripherals.WIFI)
        .expect("Failed to initialize WIFI controller");

    let wifi_interface = interfaces.sta;
    let config = embassy_net::Config::dhcpv4(Default::default());
    let seed = (rng.random() as u64) << 32 | rng.random() as u64;

    let (stack, runner) = embassy_net::new(
        wifi_interface,
        config,
        make_static!(StackResources::<3>::new()),
        seed,
    );

    spawner.must_spawn(net_task(runner));

    loop {
        Timer::after(Duration::from_secs(10)).await;
    }
}


#[embassy_executor::task]
pub async fn net_task(mut runner: Runner<'static, WifiDevice<'static>>) {
    runner.run().await
}

#[embassy_executor::task]
pub async fn flash_task(mut flash: FlashRegion<'static, FlashStorage>) {
    loop {
        Timer::after(Duration::from_millis(5000)).await;
        warn!("!Going to write to flash. This may freeze the system!");
        info!("Writing to flash result: {:?}", flash.erase(4096, 8192));
    }
}

#[embassy_executor::task]
pub async fn dummy_loop() {
    let mut count = 0;
    loop {
        Timer::after(Duration::from_millis(10)).await;
        if count >= 100 {
            info!("System is still running");
            count = 0;
        } else {
            count +=1;
        }
    }
}