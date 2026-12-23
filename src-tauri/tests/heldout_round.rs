//! Coordinator held-out papers and a fresh set of made-up papers for round 3.
//! Every business, name, number and address here is invented for tests.

use chrono::NaiveDate;
use ligpit_lib::paths::ShelfKind;
use ligpit_lib::rules::{suggest, DateOrder, SuggestInput, Suggestion};

fn d(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).expect("test date should be valid")
}

fn today() -> NaiveDate {
    d(2026, 12, 22)
}

fn input<'a>(filename: &'a str, text: &'a str) -> SuggestInput<'a> {
    SuggestInput {
        filename,
        text,
        today: today(),
        date_order: DateOrder::Dmy,
        exif_date: None,
        modified_date: None,
    }
}

struct Paper {
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_store: Option<&'static str>,
    want_store_alt: Option<&'static str>,
    want_item: Option<&'static str>,
    want_item_alt: Option<&'static str>,
    want_item_alt2: Option<&'static str>,
    want_shelf: Option<ShelfKind>,
    want_shelf_alt: Option<ShelfKind>,
    want_reminder: Option<NaiveDate>,
    allow_item_none: bool,
}

fn paper(
    name: &'static str,
    text: &'static str,
    want_date: NaiveDate,
    want_store: Option<&'static str>,
    want_item: Option<&'static str>,
    want_shelf: Option<ShelfKind>,
    want_reminder: Option<NaiveDate>,
) -> Paper {
    Paper {
        name,
        text,
        want_date,
        want_store,
        want_store_alt: None,
        want_item,
        want_item_alt: None,
        want_item_alt2: None,
        want_shelf,
        want_shelf_alt: None,
        want_reminder,
        allow_item_none: false,
    }
}

impl Paper {
    fn with_item_alt(mut self, alt: &'static str) -> Self {
        self.want_item_alt = Some(alt);
        self
    }

    fn with_store_alt(mut self, alt: &'static str) -> Self {
        self.want_store_alt = Some(alt);
        self
    }

    fn with_shelf_alt(mut self, alt: ShelfKind) -> Self {
        self.want_shelf_alt = Some(alt);
        self
    }

    fn with_item_none_ok(mut self) -> Self {
        self.allow_item_none = true;
        self
    }
}

fn heldout_three() -> Vec<Paper> {
    vec![
        paper(
            "H1",
            "OFFICIAL RECEIPT\nNo. 00412\nMANG TOMAS HARDWARE\nDate: 2026-11-03\nPaint brush 3 x 85.00\nTotal PHP 255.00\n",
            d(2026, 11, 3),
            Some("Mang Tomas Hardware"),
            Some("Paint brush"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H2",
            "STATEMENT OF ACCOUNT\nBayview Clinic\nDate 14 Nov 2026\nConsultation 1 x 800.00\nAmount due PHP 800.00\n",
            d(2026, 11, 14),
            Some("Bayview Clinic"),
            None,
            Some(ShelfKind::Medical),
            None,
        )
        .with_item_alt("Consultation"),
        paper(
            "H3",
            "Invoice Coffee House\nReceipt #221\n05/11/2026\nLatte 2 x 150.00\nTotal 300.00\n",
            d(2026, 11, 5),
            Some("Invoice Coffee House"),
            Some("Latte"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H4",
            "Delivery Hub\nSales Invoice # 9\n2026-10-02\nUSB cable 1 x 199.00\nTOTAL 199.00\n",
            d(2026, 10, 2),
            Some("Delivery Hub"),
            Some("USB cable"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H5",
            "Voltline\nReceipt\n12 Nov 2026\nEuro plug adapter 1 320.00\nTotal 320.00\n",
            d(2026, 11, 12),
            Some("Voltline"),
            Some("Euro plug adapter"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H6",
            "Greenhouse Nine\nReceipt\n12 Nov 2026\nDollar tree plant 1 x P450.00\nTotal P450.00\n",
            d(2026, 11, 12),
            Some("Greenhouse Nine"),
            Some("Dollar tree plant"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H7",
            "Hearth Bakery\n12 Nov 2026\nPound cake 1 £6.50\nTotal £6.50\n",
            d(2026, 11, 12),
            Some("Hearth Bakery"),
            Some("Pound cake"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H8",
            "Paper Lane\nReceipt\n9 Nov 2026\nBox of 12 pencils 1 x 120.00\nTotal 120.00\n",
            d(2026, 11, 9),
            Some("Paper Lane"),
            Some("Box of 12 pencils"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H9",
            "Stride\nReceipt\n9 Nov 2026\nRunning shoes size 9 1 x 2,450.00\nTotal PHP 2,450.00\n",
            d(2026, 11, 9),
            Some("Stride"),
            Some("Running shoes size 9"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("Running shoes"),
        paper(
            "H10",
            "Timber Yard\nReceipt\n9 Nov 2026\n2x4 lumber 6 x 180.00\nTotal 1,080.00\n",
            d(2026, 11, 9),
            Some("Timber Yard"),
            Some("2x4 lumber"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H11",
            "Salamat po!\nTOTAL PHP 450.00\nDesk Lamp 1 x 450.00\nDate: 2026-09-09\nSALES INVOICE No. 7788\nILAW ELECTRIC\n",
            d(2026, 9, 9),
            Some("Ilaw Electric"),
            Some("Desk Lamp"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H12",
            "Statement Eyewear\nOfficial Receipt No. 14\n1 Dec 2026\nReading glasses 1 x 990.00\nTotal 990.00\n",
            d(2026, 12, 1),
            Some("Statement Eyewear"),
            Some("Reading glasses"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H13",
            "Botika Luna\nService Invoice Nr. 77\n1 Dec 2026\nVitamin C 500mg 10 x 5.00\nTotal 50.00\n",
            d(2026, 12, 1),
            Some("Botika Luna"),
            Some("Vitamin C 500mg"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("Vitamin C"),
        paper(
            "H14",
            "Sari Corner\n2 Dec 2026\n3-in-1 coffee 5 x 12.00\nTotal 60.00\n",
            d(2026, 12, 2),
            Some("Sari Corner"),
            Some("3-in-1 coffee"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "H15",
            "Total Tools\nTax Invoice 5512\n2 Dec 2026\nCordless drill 1 x $129.00\nTotal AUD $129.00\n",
            d(2026, 12, 2),
            Some("Total Tools"),
            Some("Cordless drill"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn new_twenty_five() -> Vec<Paper> {
    vec![
        paper(
            "N1",
            "Nova Corner Store\nOFFICIALRECEIPT\nNo. 2041\nDate: l4 Mar 2O26\nPadlock 2 x 115.00\nTotal PHP 230.00\nCash 250.00\n",
            d(2026, 3, 14),
            Some("Nova Corner Store"),
            Some("Padlock"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N2",
            "Juaning Sari-Sari\nResibo\nPetsa: 7 Disyembre 2026\n3-in-1 kapeng sachet 10 x 8.00\nTotal 80.00\n",
            d(2026, 12, 7),
            Some("Juaning Sari-Sari"),
            Some("3-in-1 kapeng sachet"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N3",
            "Marigold Drugstore\nOFFICIAL RECEIPT\nDate: 05 Oktubre 2026\nParacetamol 500mg 10 tablets 2 x 45.00\nTotal PHP 90.00\nCash 100.00\n",
            d(2026, 10, 5),
            Some("Marigold Drugstore"),
            Some("Paracetamol 500mg"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N4",
            "Uptown Botika\nRESETA\nPetsa: 12 Nobyembre 2026\nAmoxicillin 500mg capsule\n",
            d(2026, 11, 12),
            Some("Uptown Botika"),
            Some("prescription"),
            Some(ShelfKind::Medical),
            None,
        ),
        paper(
            "N5",
            "Copperline Phone Repair\nREPAIR SLIP\nJob No. 318\nDate: 18 Oct 2026\nScreen replacement 1 2,850.00\nTotal 2,850.00\nWarranty: 90 days on repair\n",
            d(2026, 10, 18),
            Some("Copperline Phone Repair"),
            Some("Screen replacement"),
            Some(ShelfKind::Receipts),
            Some(d(2027, 1, 16)),
        ),
        paper(
            "N6",
            "Tomas Auto Works\nJob 72\n13 Disyembre 2026\nOil change 1 x 850.00\nTotal 850.00\nPasalamat!\n",
            d(2026, 12, 13),
            Some("Tomas Auto Works"),
            Some("Oil change"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N7",
            "QuickBite Delivery\nOrder Receipt\nTotal 545.00\nDelivery fee 55.00\nChicken meal 2 x 245.00\nDate: 21 Nov 2026\n",
            d(2026, 11, 21),
            Some("QuickBite Delivery"),
            Some("Chicken meal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N8",
            "Parcel Express\n09-11-2026 14:30\nParcel pouch 1 150.00\nRider tip 20.00\nTotal 170.00\nCash 200.00\n",
            d(2026, 11, 9),
            Some("Parcel Express"),
            Some("Parcel pouch"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N9",
            "Maple Grove Academy\nTUITION STATEMENT\nStatement Date: 3 Dec 2026\nBalance due 2 Jan 2027\nTotal PHP 4,200.00\n",
            d(2026, 12, 3),
            Some("Maple Grove Academy"),
            Some("tuition"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 2)),
        ),
        paper(
            "N10",
            "Cedar Crest Swim Club\nOFFICIAL RECEIPT\nDate: 14 Oct 2026\nMonthly dues 1 1,200.00\nTotal 1,200.00\n",
            d(2026, 10, 14),
            Some("Cedar Crest Swim Club"),
            Some("Monthly dues"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N11",
            "St. Meridian Academy\nOPISYALNARESIBO\nPetsa: 2 Disyembre 2026\nSchool activity fee 1 500.00\nTotal 500.00\n",
            d(2026, 12, 2),
            Some("St. Meridian Academy"),
            Some("School activity fee"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N12",
            "Bluewave Ferry\nFERRY TICKET\nTicket No. 8812\nDate: 4 Nov 2026\nPassenger fare 1 180.00\nTotal 180.00\n",
            d(2026, 11, 4),
            Some("Bluewave Ferry"),
            Some("Passenger fare"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N13",
            "Kilala Taxi\nReceipt No 407\n2O26-11-06\nFlag down 45.00\nMeter fare 1 x 165.00\nTotal 210.00\n",
            d(2026, 11, 6),
            Some("Kilala Taxi"),
            Some("Meter fare"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("Flag down"),
        paper(
            "N14",
            "Mabini Boarding House\nPAUPAAN NOTICE\nPetsa: 1 Disyembre 2026\nRent due: 5 Enero 2027\nHalaga: PHP 8,500.00\n",
            d(2026, 12, 1),
            Some("Mabini Boarding House"),
            Some("tenancy letter"),
            Some(ShelfKind::Important),
            Some(d(2027, 1, 5)),
        ),
        paper(
            "N15",
            "Lakeshore Apartments\nRENT RECEIPT\nNo. 112\nDate: 3 Dec 2026\nApartment rent 1 12,000.00\nTotal 12,000.00\n",
            d(2026, 12, 3),
            Some("Lakeshore Apartments"),
            Some("Apartment rent"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N16",
            "Silver Birch Insurance\nINSURANCE POLICY\nPolicy No. PL-2044\nIssued: 10 Nov 2026\nCoverage Period: 10 Nov 2026 to 9 Nov 2027\nPremium PHP 6,500.00\n",
            d(2026, 11, 10),
            Some("Silver Birch Insurance"),
            Some("insurance policy"),
            Some(ShelfKind::Important),
            Some(d(2027, 11, 9)),
        ),
        paper(
            "N17",
            "Ugnay Insurance\nPREMIUM NOTICE\nPetsa ng Statement: 15 Oktubre 2026\nTotal Premium Due: PHP 3,200.00\nDue Date: 30 Oktubre 2026\n",
            d(2026, 10, 15),
            Some("Ugnay Insurance"),
            Some("insurance premium"),
            Some(ShelfKind::Bills),
            Some(d(2026, 10, 30)),
        ),
        paper(
            "N18",
            "Send Parcel\nOrder 4421\n8 Nov 2026\nParcel 1 350.00\nDelivery fee 30.00\nTotal 380.00\nPaid 380.00\n",
            d(2026, 11, 8),
            Some("Send Parcel"),
            Some("Parcel"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N19",
            "Hatid Express\nOrder Receipt\nDate: 19 Nov 2026\nTotal 620.00\nGCash 620.00\nPork belly 1kg 1 520.00\nDelivery fee 100.00\n",
            d(2026, 11, 19),
            Some("Hatid Express"),
            Some("Pork belly 1kg"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N20",
            "Three Stars Minimart\nRECEIPT\nDate: 2l Nov 2O26\nCooking oil 1 x 90.00\nTotal 90.00\nCash 100.00\n",
            d(2026, 11, 21),
            Some("Three Stars Minimart"),
            Some("Cooking oil"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N21",
            "Riverbend Rowing Club\nCLUB DUES STATEMENT\nDate: 5 Dec 2026\nAnnual dues 1 1,200.00\nAmount due 1,200.00\nDue date 20 Dec 2026\n",
            d(2026, 12, 5),
            Some("Riverbend Rowing Club"),
            Some("Annual dues"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 20)),
        ),
        paper(
            "N22",
            "Harborline Rail\nTRAIN TICKET\nDate: 3 Nov 2026\nOne way fare 1 75.00\nTotal 75.00\n",
            d(2026, 11, 3),
            Some("Harborline Rail"),
            Some("One way fare"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N23",
            "Greenfield Lumber & Hardware\nOfficial Receipt\nDate: 10 Nov 2026\nBox of 24 nails 2 x 40.00\n2x4 lumber 5 x 120.00\nTotal 680.00\n",
            d(2026, 11, 10),
            Some("Greenfield Lumber & Hardware"),
            Some("Box of 24 nails"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "N24",
            "Coral Dental Clinic\nSTATEMENT OF ACCOUNT\nDate: 17 Nov 2026\nDental cleaning 1 x 1,500.00\nAmount due PHP 1,500.00\n",
            d(2026, 11, 17),
            Some("Coral Dental Clinic"),
            None,
            Some(ShelfKind::Medical),
            None,
        ),
        paper(
            "N25",
            "Kubo Store\n12-11-2026\nTotal 140.00\nPan de sal 10 x 8.00\nCheese 1 60.00\nCash 200.00\n",
            d(2026, 11, 12),
            Some("Kubo Store"),
            Some("Pan de sal"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn heldout_four() -> Vec<Paper> {
    vec![
        paper(
            "K1",
            "Kape Corner\nOur menu\nLatte 150.00\nFlat white 160.00\nMocha 170.00\nPrices include VAT\n",
            today(),
            None,
            None,
            None,
            None,
        )
        .with_store_alt("Kape Corner"),
        paper(
            "K2",
            "Timber Yard\nQUOTATION No. 88\n2 Dec 2026\n2x4 lumber 40 x 180.00\nPlywood 6 x 720.00\nTotal 11,520.00\nValid until 16 Dec 2026\n",
            d(2026, 12, 2),
            Some("Timber Yard"),
            None,
            None,
            None,
        )
        .with_shelf_alt(ShelfKind::Important),
        paper(
            "K3",
            "Harbor Foods Inc\nPAYSLIP\nPay period 1 Nov 2026 to 15 Nov 2026\nBasic pay 12,500.00\nOvertime 1,250.00\nSSS 581.30\nNet pay 13,168.70\n",
            d(2026, 11, 15),
            Some("Harbor Foods Inc"),
            None,
            None,
            None,
        ),
        paper(
            "K4",
            "Orchid Bank\nStatement of Account\n1 Dec 2026\nOpening balance 5,200.00\nClinic payment 800.00\nClosing balance 4,400.00\n",
            d(2026, 12, 1),
            Some("Orchid Bank"),
            None,
            Some(ShelfKind::Bills),
            None,
        ),
        paper(
            "K5",
            "Paper Lane\nPurchase Order 5519\n3 Dec 2026\nCopy paper 10 x 220.00\nTotal 2,200.00\nDeliver by 10 Dec 2026\n",
            d(2026, 12, 3),
            Some("Paper Lane"),
            None,
            None,
            None,
        ),
        paper(
            "K6",
            "San Lazaro Medical Center\nOfficial Receipt No. 90\n4 Dec 2026\nChest X-ray 1 x 950.00\nTotal 950.00\nPaid cash\n",
            d(2026, 12, 4),
            Some("San Lazaro Medical Center"),
            Some("Chest X-ray"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("X-ray")
        .with_shelf_alt(ShelfKind::Medical),
        paper(
            "K7",
            "Paws Animal Clinic\nStatement of Account\n4 Dec 2026\nRabies vaccine 600.00\nAmount due 600.00\nDue date 18 Dec 2026\n",
            d(2026, 12, 4),
            Some("Paws Animal Clinic"),
            None,
            Some(ShelfKind::Medical),
            Some(d(2026, 12, 18)),
        )
        .with_shelf_alt(ShelfKind::Bills),
        paper(
            "K8",
            "Bright Lab Diagnostics\nLaboratory Result\n4 Dec 2026\nHemoglobin 13.5\nGlucose 98.0\nTotal Cholesterol 180.0\n",
            d(2026, 12, 4),
            Some("Bright Lab Diagnostics"),
            Some("lab result"),
            Some(ShelfKind::Medical),
            None,
        )
        .with_item_alt("Laboratory Result"),
        paper(
            "K9",
            "Volt Depot\nOfficial Receipt\n5 Dec 2026\nRice cooker 1 x 1,899.00\nTotal 1,899.00\nKeep this for your 1 year warranty booklet\n",
            d(2026, 12, 5),
            Some("Volt Depot"),
            Some("Rice cooker"),
            Some(ShelfKind::Receipts),
            Some(d(2027, 12, 5)),
        ),
        paper(
            "K10",
            "Sari Corner\nResibo\n5 Dec 2026\n7-Up 1.5L 2 x 68.00\nKabuuan 136.00\n",
            d(2026, 12, 5),
            Some("Sari Corner"),
            Some("7-Up 1.5L"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("7-Up"),
        paper(
            "K11",
            "Corner Store\nReceipt\n5 Dec 2026\n100 Plus drink 1 x 45.00\nTotal 45.00\n",
            d(2026, 12, 5),
            Some("Corner Store"),
            Some("100 Plus drink"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("100 Plus"),
        paper(
            "K12",
            "8 Days Mart\nReceipt\n5 Dec 2026\nSiopao 1 x 40.00\nTotal 40.00\n",
            d(2026, 12, 5),
            Some("8 Days Mart"),
            Some("Siopao"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "K13",
            "Iron House Gym\nMembership dues\n5 Dec 2026\nAmount due PHP 1,500.00\nDue date: 20 Dec 2026\n",
            d(2026, 12, 5),
            Some("Iron House Gym"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 20)),
        ),
        paper(
            "K14",
            "Orchid Bank Credit Card\nStatement date 3 Dec 2026\nTotal amount due 8,420.55\nMinimum amount due 500.00\nPayment due date 28 Dec 2026\n",
            d(2026, 12, 3),
            Some("Orchid Bank Credit Card"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 28)),
        )
        .with_store_alt("Orchid Bank"),
        paper(
            "K15",
            "Coast Plumbing\nTax Invoice 301\n5 Dec 2026\nLeak repair 1 x $220.00\nTotal AUD $220.00\nPayment due 19 Dec 2026\n",
            d(2026, 12, 5),
            Some("Coast Plumbing"),
            Some("Leak repair"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 19)),
        ),
        paper(
            "K16",
            "Cool Home Appliances\nWarranty Card\nProduct: Kettle\nDate of purchase: 6 Dec 2026\nWarranty period: 12 months\n",
            d(2026, 12, 6),
            Some("Cool Home Appliances"),
            Some("Kettle"),
            Some(ShelfKind::Warranties),
            Some(d(2027, 12, 6)),
        ),
        paper(
            "K17",
            "Harbor College\nReport of Grades\nMathematics 1.75\nEnglish 1.50\nTotal units 6.0\n4 Dec 2026\n",
            d(2026, 12, 4),
            Some("Harbor College"),
            None,
            None,
            None,
        )
        .with_shelf_alt(ShelfKind::Important),
        paper(
            "K18",
            "Pancakes\nFlour 2 cups\nMilk 1.5 cups\nEggs 2\nTotal time 20 minutes\n",
            today(),
            None,
            None,
            None,
            None,
        ),
        paper(
            "K19",
            "Island Air\nE-Ticket Receipt\nPassenger: Robin Sample\nFlight IA 204 9 Jan 2027\nTotal fare PHP 3,240.00\nIssued 5 Dec 2026\n",
            d(2026, 12, 5),
            Some("Island Air"),
            None,
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "K20",
            "Botika Luna\nOFFICIAL RECE1PT\nO6 Dec 2O26\nCetirizine 10mg 3 x 8.50\nT0TAL 25.50\n",
            d(2026, 12, 6),
            Some("Botika Luna"),
            Some("Cetirizine 10mg"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn new_twenty_five_traps() -> Vec<Paper> {
    vec![
        paper(
            "T1",
            "Summit Timber\nQUOTATION QT-44\n14 Nov 2026\nPlywood 8 x 650.00\nTotal 5,200.00\nValid until 28 Nov 2026\n",
            d(2026, 11, 14),
            Some("Summit Timber"),
            None,
            None,
            None,
        ),
        paper(
            "T2",
            "Bituin Builders\nESTIMATE / TANTIYA\n16 Nov 2026\nCement 20 x 250.00\nTotal 5,000.00\n",
            d(2026, 11, 16),
            Some("Bituin Builders"),
            None,
            None,
            None,
        ),
        paper(
            "T3",
            "Pacific Imports\nPROFORMA INVOICE PF-9\n17 Nov 2026\nPrinter ink 4 x 450.00\nTotal 1,800.00\n",
            d(2026, 11, 17),
            Some("Pacific Imports"),
            None,
            None,
            None,
        ),
        paper(
            "T4",
            "Northfield Office\nPURCHASE ORDER PO-332\n18 Nov 2026\nBond paper 12 x 180.00\nTotal 2,160.00\n",
            d(2026, 11, 18),
            Some("Northfield Office"),
            None,
            None,
            None,
        ),
        paper(
            "T5",
            "Bloom Florist\nORDER FORM 702\n19 Nov 2026\nRose bouquet 2 x 850.00\nTotal 1,700.00\n",
            d(2026, 11, 19),
            Some("Bloom Florist"),
            None,
            None,
            None,
        ),
        paper(
            "T6",
            "Metro Parts\nPRICE LIST 2026\n20 Nov 2026\nBrake pad 900.00\nOil filter 350.00\n",
            d(2026, 11, 20),
            Some("Metro Parts"),
            None,
            None,
            None,
        ),
        paper(
            "T7",
            "Kusina ni Maria\nMENU / TALAAN NG PAGKAIN\n21 Nov 2026\nAdobo 180.00\nSinigang 200.00\n",
            d(2026, 11, 21),
            Some("Kusina ni Maria"),
            None,
            None,
            None,
        ),
        paper(
            "T8",
            "Greenfield Depot\nDELIVERY NOTE DN-55\n22 Nov 2026\nFloor tiles 5 x 900.00\nTotal 4,500.00\nReceived by: ____\n",
            d(2026, 11, 22),
            Some("Greenfield Depot"),
            None,
            None,
            None,
        ),
        paper(
            "T9",
            "Harbor Supply\nPACKING LIST\n23 Nov 2026\nCable ties 10 x 25.00\nTotal 250.00\n",
            d(2026, 11, 23),
            Some("Harbor Supply"),
            None,
            None,
            None,
        ),
        paper(
            "T10",
            "Luzon Textile\nPAYSLIP / SWELDO\nPay period 1 Nov 2026 to 15 Nov 2026\nBasic pay 14,000.00\nNet pay 12,800.00\n",
            d(2026, 11, 15),
            Some("Luzon Textile"),
            None,
            None,
            None,
        ),
        paper(
            "T11",
            "Mabini Trading\nBUDGET PLAN\n24 Nov 2026\nGroceries 8,000.00\nRent 12,000.00\nTotal 20,000.00\n",
            d(2026, 11, 24),
            Some("Mabini Trading"),
            None,
            None,
            None,
        ),
        paper(
            "T12",
            "Clearwater Spa\nBilling Statement\n25 Nov 2026\nMassage 2 x 600.00\nTotal 1,200.00\nAmount due 1,200.00\nDue date 10 Dec 2026\n",
            d(2026, 11, 25),
            Some("Clearwater Spa"),
            Some("Massage"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 10)),
        ),
        paper(
            "T13",
            "Bright Print\nTAX INVOICE 812\n26 Nov 2026\nFlyers 500 x 2.00\nTotal 1,000.00\nPAID\nCash 1,000.00\n",
            d(2026, 11, 26),
            Some("Bright Print"),
            Some("Flyers"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "T14",
            "Summit Repairs\nSALES INVOICE 915\n27 Nov 2026\nValve replacement 1 x 2,500.00\nTotal 2,500.00\nPayment due 12 Dec 2026\n",
            d(2026, 11, 27),
            Some("Summit Repairs"),
            Some("Valve replacement"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 12)),
        ),
        paper(
            "T15",
            "Rivera Dental\nINVOICE 204\n28 Nov 2026\nTooth extraction 1 x 3,000.00\nTotal 3,000.00\nBalance due PHP 1,500.00\n",
            d(2026, 11, 28),
            Some("Rivera Dental"),
            Some("Tooth extraction"),
            Some(ShelfKind::Bills),
            None,
        ),
        paper(
            "T16",
            "Rivera Dental\nINVOICE 205\n29 Nov 2026\nDental cleaning 1 x 1,500.00\nTotal 1,500.00\nPaid in full\nBalance due 0.00\n",
            d(2026, 11, 29),
            Some("Rivera Dental"),
            Some("Dental cleaning"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "T17",
            "Harbor Bank Credit Card Statement\nStatement date 2 Dec 2026\nTotal amount due 4,500.00\nMinimum amount due 500.00\nPayment due date 20 Dec 2026\n",
            d(2026, 12, 2),
            Some("Harbor Bank"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 20)),
        ),
        paper(
            "T18",
            "Orchid Bank\nStatement of Account\n3 Dec 2026\nOpening balance 9,000.00\nClinic payment 1,200.00\nClosing balance 7,800.00\n",
            d(2026, 12, 3),
            Some("Orchid Bank"),
            None,
            Some(ShelfKind::Bills),
            None,
        ),
        paper(
            "T19",
            "Desert Plumbing\nTax Invoice 410\n4 Dec 2026\nPipe repair 1 x $180.00\nTotal AUD $180.00\nPayment due 18 Dec 2026\n",
            d(2026, 12, 4),
            Some("Desert Plumbing"),
            Some("Pipe repair"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 18)),
        ),
        paper(
            "T20",
            "Desert Plumbing\nTax Invoice 411\n5 Dec 2026\nPipe repair 1 x $180.00\nTotal AUD $180.00\nPaid\n",
            d(2026, 12, 5),
            Some("Desert Plumbing"),
            Some("Pipe repair"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "T21",
            "Tindahan ni Lola\nLISTAHAN NG PRESYO\n6 Dec 2026\nSuka 1L 85.00\nToyo 1L 95.00\n",
            d(2026, 12, 6),
            Some("Tindahan ni Lola"),
            None,
            None,
            None,
        ),
        paper(
            "T22",
            "Kubo Supplies\nPORMANG ORDER 12\n7 Dec 2026\nBallpen 20 x 15.00\nTotal 300.00\n",
            d(2026, 12, 7),
            Some("Kubo Supplies"),
            None,
            None,
            None,
        ),
        paper(
            "T23",
            "Skyline Air\nE-Ticket Receipt\nPassenger: Sample Flyer\nFlight SL 18 6 Jan 2027\nTotal fare PHP 2,400.00\nIssued 9 Dec 2026\n",
            d(2026, 12, 9),
            Some("Skyline Air"),
            None,
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "T24",
            "Mercury Mart\nOfficial Receipt\nDate: 10 Dec 2026\n1000 Island dressing 1 x 120.00\nTotal 120.00\n",
            d(2026, 12, 10),
            Some("Mercury Mart"),
            Some("1000 Island dressing"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "T25",
            "Mercury Mart\nOfficial Receipt\nDate: 11 Dec 2026\n3 x Ballpen 15.00\nTotal 45.00\n",
            d(2026, 12, 11),
            Some("Mercury Mart"),
            Some("Ballpen"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn heldout_five() -> Vec<Paper> {
    vec![
        paper(
            "P1",
            "Mang Tomas Grill\nOrder No. 45\n5 Dec 2026\nPork sisig 1 220.00\nRice 2 40.00\nTotal 260.00\nCash 300.00\nChange 40.00\n",
            d(2026, 12, 5),
            Some("Mang Tomas Grill"),
            Some("Pork sisig"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P2",
            "Blue Door Cafe\nOfficial Receipt 1207\n6 Dec 2026\nSet Menu A 2 x 350.00\nIced tea 2 x 60.00\nTotal 820.00\nGCash 820.00\n",
            d(2026, 12, 6),
            Some("Blue Door Cafe"),
            Some("Set Menu A"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P3",
            "Metro Fiber\nBilling Statement\nStatement date 20 Dec 2026\nPrevious balance 1,499.00\nPayment received 1,499.00\nCurrent charges 1,499.00\nTotal amount due 1,499.00\nDue date 9 Jan 2027\n",
            d(2026, 12, 20),
            Some("Metro Fiber"),
            Some("internet"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 9)),
        )
        .with_item_none_ok(),
        paper(
            "P4",
            "Metro Fiber\nPayment Receipt\n10 Dec 2026\nAmount paid 1,499.00\nBalance due 0.00\nThank you for your payment\n",
            d(2026, 12, 10),
            Some("Metro Fiber"),
            None,
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P5",
            "Reyes Auto Works\nCost Estimate\n11 Dec 2026\nBrake pads 1 x 1,800.00\nLabor 1 x 900.00\nEstimated total 2,700.00\n",
            d(2026, 12, 11),
            Some("Reyes Auto Works"),
            None,
            None,
            None,
        ),
        paper(
            "P6",
            "Quote & Co Books\nReceipt 5521\n12 Dec 2026\nNoli Me Tangere 1 x 350.00\nTotal 350.00\nCash 500.00\nChange 150.00\n",
            d(2026, 12, 12),
            Some("Quote & Co Books"),
            Some("Noli Me Tangere"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P7",
            "Menudo House\nOR 7781\n12 Dec 2026\nMenudo 2 x 95.00\nTotal 190.00\nCash 200.00\nChange 10.00\n",
            d(2026, 12, 12),
            Some("Menudo House"),
            Some("Menudo"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P8",
            "Volt Center\nWarranty Card\nElectric fan EF-200\nDate of purchase 3 Dec 2026\nWarranty period 12 months\n",
            d(2026, 12, 3),
            Some("Volt Center"),
            Some("Electric fan EF-200"),
            Some(ShelfKind::Warranties),
            Some(d(2027, 12, 3)),
        )
        .with_item_none_ok(),
        paper(
            "P9",
            "Lola Nena Kitchen\nSales Receipt\n13 Dec 2026\nKare-kare 1 x 480.00\nDelivery fee 60.00\nTotal 540.00\nPaid by card\n",
            d(2026, 12, 13),
            Some("Lola Nena Kitchen"),
            Some("Kare-kare"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P10",
            "Santos Apartments\nRent Invoice\n20 Dec 2026\nJanuary rent 12,000.00\nBalance due 12,000.00\nPlease pay by 5 Jan 2027\n",
            d(2026, 12, 20),
            Some("Santos Apartments"),
            Some("January rent"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 5)),
        )
        .with_item_none_ok(),
        paper(
            "P11",
            "Northline Hardware\nDelivery Receipt 300\n14 Dec 2026\nCement bags 20\nSteel bars 50\nReceived by: __________\n",
            d(2026, 12, 14),
            Some("Northline Hardware"),
            None,
            None,
            None,
        ),
        paper(
            "P12",
            "Casa Muebles\nSales Invoice 77\n15 Dec 2026\nDining table 1 x 18,000.00\nDeposit paid 5,000.00\nBalance due 13,000.00\nDue date 20 Jan 2027\n",
            d(2026, 12, 15),
            Some("Casa Muebles"),
            Some("Dining table"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 20)),
        ),
        paper(
            "P13",
            "Budget Mart\n15 Dec 2026\nShampoo 1 85.00\nBread 1 65.00\nTotal 150.00\nCash 200.00\nChange 50.00\n",
            d(2026, 12, 15),
            Some("Budget Mart"),
            Some("Shampoo"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P14",
            "Republic of Testland\nPassport\nSurname DELA CRUZ\nDate of issue 4 Mar 2021\nDate of expiry 3 Mar 2031\n",
            d(2021, 3, 4),
            None,
            Some("passport"),
            None,
            Some(d(2031, 3, 3)),
        )
        .with_store_alt("Republic of Testland")
        .with_shelf_alt(ShelfKind::Ids),
        paper(
            "P15",
            "Dr Ana Lim, Family Medicine\nPrescription\n16 Dec 2026\nAmoxicillin 500mg capsule\nTake 1 capsule 3 times a day\n",
            d(2026, 12, 16),
            None,
            Some("prescription"),
            Some(ShelfKind::Medical),
            None,
        )
        .with_store_alt("Dr Ana Lim, Family Medicine"),
        paper(
            "P16",
            "Total Home Depot\nReceipt 991\n17 Dec 2026\nTotal Clean soap 2 x 45.00\nBucket 1 x 120.00\nTotal 210.00\nCash 210.00\n",
            d(2026, 12, 17),
            Some("Total Home Depot"),
            Some("Total Clean soap"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P17",
            "Orchid Bank\nCredit Card Statement\nStatement date 18 Dec 2026\nTotal amount due 8,240.00\nMinimum amount due 500.00\nPayment due date 7 Jan 2027\n",
            d(2026, 12, 18),
            Some("Orchid Bank"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 7)),
        ),
        paper(
            "P18",
            "Sole Street Shoes\nReceipt No 3312\n18 Dec 2026\nRunning shoes 1 x 2,499.00\nTotal 2,499.00\nVisa approved\nUnpaid layaway items are returned to stock after 30 days\n",
            d(2026, 12, 18),
            Some("Sole Street Shoes"),
            Some("Running shoes"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P19",
            "Aling Nena Sari-Sari\nResibo\n19 Dis 2026\nMantika 1 x 75.00\nBigas 5 kg 1 x 260.00\nKabuuan 335.00\nBayad 500.00\nSukli 165.00\n",
            d(2026, 12, 19),
            Some("Aling Nena Sari-Sari"),
            Some("Mantika"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "P20",
            "Pixel Print Shop\nInvoice 2210\n19 Dec 2026\nBusiness cards 200 x 2.50\nTotal 500.00\nAmount due 500.00\nPAID 19 Dec 2026\n",
            d(2026, 12, 19),
            Some("Pixel Print Shop"),
            Some("Business cards"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn new_twenty_five_shop_traps() -> Vec<Paper> {
    vec![
        paper(
            "R1",
            "Budget Mart\n15 Dec 2026\nTissue roll 1 55.00\nSoap 1 45.00\nTotal 100.00\nCash 200.00\nChange 100.00\n",
            d(2026, 12, 15),
            Some("Budget Mart"),
            Some("Tissue roll"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R2",
            "Quote Coffee House\nOfficial Receipt 44\n16 Dec 2026\nFlat white 1 x 160.00\nTotal 160.00\nCash 200.00\nChange 40.00\n",
            d(2026, 12, 16),
            Some("Quote Coffee House"),
            Some("Flat white"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R3",
            "Menu House Eatery\nReceipt 305\n17 Dec 2026\nPancit 1 x 120.00\nTotal 120.00\nVisa approved\n",
            d(2026, 12, 17),
            Some("Menu House Eatery"),
            Some("Pancit"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R4",
            "Order Up Diner\nSales Receipt 18\n18 Dec 2026\nClub sandwich 1 x 180.00\nTotal 180.00\nGCash 180.00\n",
            d(2026, 12, 18),
            Some("Order Up Diner"),
            Some("Club sandwich"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R5",
            "Estimate Tailoring\nOfficial Receipt 12\n19 Dec 2026\nTrouser hem 1 x 150.00\nTotal 150.00\nCash 200.00\nChange 50.00\n",
            d(2026, 12, 19),
            Some("Estimate Tailoring"),
            Some("Trouser hem"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R6",
            "Price Right Grocery\nReceipt 61\n20 Dec 2026\nMilk 1 95.00\nTotal 95.00\nCash 100.00\nChange 5.00\n",
            d(2026, 12, 20),
            Some("Price Right Grocery"),
            Some("Milk"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R7",
            "Delivery Hub Express\nOrder Receipt 82\n21 Dec 2026\nParcel pouch 1 x 30.00\nTotal 30.00\nCash 50.00\nChange 20.00\n",
            d(2026, 12, 21),
            Some("Delivery Hub Express"),
            Some("Parcel pouch"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R8",
            "Statement Stationery\nReceipt 93\n22 Dec 2026\nNotebook 2 x 50.00\nTotal 100.00\nCard approved 100.00\n",
            d(2026, 12, 22),
            Some("Statement Stationery"),
            Some("Notebook"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R9",
            "Bill's Bakeshop\nReceipt 104\n23 Dec 2026\nPandesal 6 x 10.00\nTotal 60.00\nCash 100.00\nChange 40.00\n",
            d(2026, 12, 23),
            Some("Bill's Bakeshop"),
            Some("Pandesal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R10",
            "Due Date Diner\nOfficial Receipt 15\n24 Dec 2026\nOmelette 1 x 170.00\nTotal 170.00\nCash 200.00\nChange 30.00\n",
            d(2026, 12, 24),
            Some("Due Date Diner"),
            Some("Omelette"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R11",
            "Balance Barbers\nReceipt 26\n25 Dec 2026\nHaircut 1 x 250.00\nTotal 250.00\nCash 300.00\nChange 50.00\n",
            d(2026, 12, 25),
            Some("Balance Barbers"),
            Some("Haircut"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R12",
            "Credit Corner Store\nSales Receipt 37\n26 Dec 2026\nDetergent 1 x 180.00\nTotal 180.00\nVisa approved\n",
            d(2026, 12, 26),
            Some("Credit Corner Store"),
            Some("Detergent"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R13",
            "Loan Star Cafe\nReceipt 48\n27 Dec 2026\nBeef tapa 1 x 220.00\nTotal 220.00\nCash 300.00\nChange 80.00\n",
            d(2026, 12, 27),
            Some("Loan Star Cafe"),
            Some("Beef tapa"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R14",
            "Budget Sari-Sari\nResibo\n28 Dis 2026\nSabon 1 x 45.00\nBigas 1 x 60.00\nKabuuan 105.00\nBayad 200.00\nSukli 95.00\n",
            d(2026, 12, 28),
            Some("Budget Sari-Sari"),
            Some("Sabon"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R15",
            "Menu ni Aling Rosa\nResibo\n29 Dis 2026\nAdobo 1 x 120.00\nKanin 1 x 20.00\nKabuuan 140.00\nBayad 200.00\nSukli 60.00\n",
            d(2026, 12, 29),
            Some("Menu ni Aling Rosa"),
            Some("Adobo"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R16",
            "Order Express Sari-Sari\nResibo\n30 Dis 2026\nKape 1 x 35.00\nAsukal 1 x 25.00\nKabuuan 60.00\nBayad 100.00\nSukli 40.00\n",
            d(2026, 12, 30),
            Some("Order Express Sari-Sari"),
            Some("Kape"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R17",
            "Presyo Mart\nReceipt 71\n31 Dec 2026\nBiskwit 1 x 30.00\nTotal 30.00\nCash 50.00\nChange 20.00\n",
            d(2026, 12, 31),
            Some("Presyo Mart"),
            Some("Biskwit"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R18",
            "Harbor Sports\nReceipt 881\n18 Dec 2026\nJersey 1 x 850.00\nTotal 850.00\nCard approved\nUnpaid items are returned to stock after 30 days\n",
            d(2026, 12, 18),
            Some("Harbor Sports"),
            Some("Jersey"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R19",
            "Maple Books\nOfficial Receipt 112\n19 Dec 2026\nWorkbook 1 x 300.00\nTotal 300.00\nCash 500.00\nChange 200.00\nOverdue library fees are due at the front desk\n",
            d(2026, 12, 19),
            Some("Maple Books"),
            Some("Workbook"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R20",
            "Pixel Print Spot\nTax Invoice 331\n20 Dec 2026\nFlyers 100 x 2.00\nTotal 200.00\nAmount due 0.00\nUnpaid layaway items are returned to stock\n",
            d(2026, 12, 20),
            Some("Pixel Print Spot"),
            Some("Flyers"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R21",
            "Casa Sound\nRepair Invoice\n21 Dec 2026\nSpeaker repair 1 x 900.00\nTotal 900.00\nAmount due 900.00\nDue date 5 Jan 2027\n",
            d(2026, 12, 21),
            Some("Casa Sound"),
            Some("Speaker repair"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 5)),
        ),
        paper(
            "R22",
            "Casa Wood\nSales Invoice 78\n15 Dec 2026\nDining chair 1 x 4,000.00\nTable lamp 1 x 1,000.00\nBalance due 5,000.00\nDue date 22 Jan 2027\n",
            d(2026, 12, 15),
            Some("Casa Wood"),
            Some("Dining chair"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 22)),
        ),
        paper(
            "R23",
            "Budget Corner\n14 Dec 2026\nBallpen 2 x 15.00\nTotal 30.00\nCash 50.00\nChange 20.00\n",
            d(2026, 12, 14),
            Some("Budget Corner"),
            Some("Ballpen"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R24",
            "Order House\nReceipt 9\n15 Dec 2026\nPizza 1 x 300.00\nTotal 300.00\nVisa approved\nUnpaid balances accrue interest\n",
            d(2026, 12, 15),
            Some("Order House"),
            Some("Pizza"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "R25",
            "Menu ng Bahay\nResibo\n16 Dis 2026\nSinigang 1 x 180.00\nKabuuan 180.00\nBayad 200.00\nSukli 20.00\n",
            d(2026, 12, 16),
            Some("Menu ng Bahay"),
            Some("Sinigang"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

fn heldout_six() -> Vec<Paper> {
    vec![
        paper(
            "S1",
            "Order Up Diner\nReceipt No. 8841\n14 Dec 2026\nTapsilog 2 x 145.00\nCoffee 1 x 60.00\nTotal 350.00\nCash 400.00\nChange 50.00\n",
            d(2026, 12, 14),
            Some("Order Up Diner"),
            Some("Tapsilog"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S2",
            "Delivery Dan's Furniture\nSales Invoice 00912\n9 Dec 2026\nSofa bed 1 14,500.00\nDelivery fee 500.00\nTotal 15,000.00\nPaid by card\n",
            d(2026, 12, 9),
            Some("Delivery Dan's Furniture"),
            Some("Sofa bed"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_store_alt("Delivery Dan's"),
        paper(
            "S3",
            "Aling Nena Catering\nQuotation\nValid until 30 Jan 2027\nParty package 50 pax 25,000.00\nDownpayment required 5,000.00\nTotal 25,000.00\n",
            today(),
            Some("Aling Nena Catering"),
            None,
            None,
            None,
        ),
        paper(
            "S4",
            "Lakeside Water District\nNotice of Disconnection\nDate 22 Dec 2026\nUnpaid balance 1,240.50\nPay on or before 5 Jan 2027 to avoid disconnection\n",
            d(2026, 12, 22),
            Some("Lakeside Water District"),
            Some("water"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 5)),
        )
        .with_store_alt("Lakeside Water")
        .with_item_none_ok(),
        paper(
            "S5",
            "Hanako Electronics\nCertificate of Warranty\nRice cooker RC-18\nPurchased 3 Dec 2026\nWarranty period 24 months\n",
            d(2026, 12, 3),
            Some("Hanako Electronics"),
            Some("Rice cooker RC-18"),
            Some(ShelfKind::Warranties),
            Some(d(2028, 12, 3)),
        )
        .with_item_alt("Rice cooker")
        .with_item_none_ok(),
        paper(
            "S6",
            "St. Clare Clinic\nLaboratory Result\nPatient: Sample Person\nDate: 21 Dec 2026\nFasting blood sugar 5.1 mmol/L\n",
            d(2026, 12, 21),
            Some("St. Clare Clinic"),
            Some("lab result"),
            Some(ShelfKind::Medical),
            None,
        )
        .with_item_none_ok(),
        paper(
            "S7",
            "Balance Yoga Studio\nReceipt\n4 Dec 2026\n10 class pass 1 3,500.00\nTotal 3,500.00\nPaid GCash\nClasses expire after 90 days\n",
            d(2026, 12, 4),
            Some("Balance Yoga Studio"),
            Some("10 class pass"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S8",
            "Republic of Example\nDriver's License\nName: Sample Person\nLicense No. X00-00-000000\nDate of Issue 18 Aug 2026\nExpiration Date 18 Aug 2031\n",
            d(2026, 8, 18),
            None,
            Some("driver's license"),
            Some(ShelfKind::Ids),
            Some(d(2031, 8, 18)),
        )
        .with_store_alt("Republic of Example"),
        paper(
            "S9",
            "Price Street Bakery\n11 Dec 2026\nPandesal 20 pcs 100.00\nEnsaymada 4 pcs 120.00\nTOTAL 220.00\nCASH 500.00\nSUKLI 280.00\nUnpaid orders are not reserved\n",
            d(2026, 12, 11),
            Some("Price Street Bakery"),
            Some("Pandesal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S10",
            "Northstar Mobile\nStatement of Account\nAccount 555-0101\nBilling period 1 Nov to 30 Nov 2026\nLast payment 899.00 received 2 Nov 2026\nAmount due 899.00\nDue 28 Dec 2026\n",
            d(2026, 11, 30),
            Some("Northstar Mobile"),
            Some("phone"),
            Some(ShelfKind::Bills),
            Some(d(2026, 12, 28)),
        )
        .with_item_none_ok(),
        paper(
            "S11",
            "Tala Crafts\nPacking List\nOrder 3310\n15 Dec 2026\nWoven basket x 3\nCandle x 2\n",
            d(2026, 12, 15),
            Some("Tala Crafts"),
            None,
            None,
            None,
        ),
        paper(
            "S12",
            "Notice Board Print Shop\nOR No. 2231\n13 Dec 2026\nTarpaulin 3x4 1 480.00\nTotal 480.00\nAmount tendered 500.00\nChange 20.00\n",
            d(2026, 12, 13),
            Some("Notice Board Print Shop"),
            Some("Tarpaulin 3x4"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S13",
            "Mabini Learning Center\nOfficial Receipt 5519\n7 Dec 2026\nReceived from: Sample Parent\nTuition fee December 4,000.00\nTotal 4,000.00\nBalance 0.00\n",
            d(2026, 12, 7),
            Some("Mabini Learning Center"),
            Some("Tuition fee December"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S14",
            "Mabini Learning Center\nAssessment of Fees\nTuition fee 12,000.00\nPaid 4,000.00\nRemaining balance 8,000.00\nNext payment due 7 Jan 2027\n",
            today(),
            Some("Mabini Learning Center"),
            Some("tuition"),
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 7)),
        )
        .with_shelf_alt(ShelfKind::Important),
        paper(
            "S15",
            "Hilltop Hardware\nRefund Slip\n16 Dec 2026\nCordless drill 1 -2,300.00\nRefund total 2,300.00\n",
            d(2026, 12, 16),
            Some("Hilltop Hardware"),
            Some("Cordless drill"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S16",
            "Lease Agreement\nDate: 1 Jan 2027\nLessor: Sample Owner\nLessee: Sample Renter\nTerm: one year, ending 31 Dec 2027\nMonthly rent 9,000.00\n",
            d(2027, 1, 1),
            None,
            Some("lease agreement"),
            Some(ShelfKind::Important),
            None,
        )
        .with_store_alt("Sample Owner"),
        paper(
            "S17",
            "May's Flower Shop\nReceipt 77\n14 Feb 2026\nRoses 12 stems 600.00\nTotal 600.00\nCash 600.00\n",
            d(2026, 2, 14),
            Some("May's Flower Shop"),
            Some("Roses"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("Roses 12 stems"),
        paper(
            "S18",
            "Marso Coffee\n2 Dec 2026\nDec Special Blend 1 280.00\nTotal 280.00\nVisa ending 4242\n",
            d(2026, 12, 2),
            Some("Marso Coffee"),
            Some("Dec Special Blend"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "S19",
            "Tindahan ni Badyet\nResibo\n19 Dis 2026\nBigas 5 kilo 275.00\nKabuuan 275.00\nBayad 300.00\nSukli 25.00\n",
            d(2026, 12, 19),
            Some("Tindahan ni Badyet"),
            Some("Bigas"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_alt("Bigas 5 kilo"),
        paper(
            "S20",
            "Kusina Uno\nMenu\nAdobo 180.00\nSinigang 210.00\nHalo-halo 95.00\nPrices may change\n",
            today(),
            Some("Kusina Uno"),
            None,
            None,
            None,
        ),
        paper(
            "S21",
            "Statement Realty\nAssociation dues January 2027\nAmount due 1,800.00\nDue date 15 Jan 2027\nUnpaid dues earn 2% interest\n",
            today(),
            Some("Statement Realty"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 15)),
        ),
        paper(
            "S22",
            "Paid Parking Plaza\n20 Dec 2026\nParking 3 hrs 90.00\nTotal 90.00\nCash 100.00\nChange 10.00\n",
            d(2026, 12, 20),
            Some("Paid Parking Plaza"),
            Some("Parking"),
            Some(ShelfKind::Receipts),
            None,
        )
        .with_item_none_ok(),
    ]
}

fn new_sixteen_shop_name_traps() -> Vec<Paper> {
    vec![
        paper(
            "U1",
            "House of Budget\nReceipt 12\n14 Dec 2026\nTable lamp 1 x 450.00\nTotal 450.00\nCash 500.00\nChange 50.00\n",
            d(2026, 12, 14),
            Some("House of Budget"),
            Some("Table lamp"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U2",
            "Cafe at Badyet\nReceipt 13\n15 Dec 2026\nCoffee 1 x 80.00\nTotal 80.00\nCash 100.00\nChange 20.00\n",
            d(2026, 12, 15),
            Some("Cafe at Badyet"),
            Some("Coffee"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U3",
            "Books & Quote\nReceipt 14\n16 Dec 2026\nNotebook 1 x 60.00\nTotal 60.00\nCash 100.00\nChange 40.00\n",
            d(2026, 12, 16),
            Some("Books & Quote"),
            Some("Notebook"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U4",
            "Corner Shop Budget\nReceipt 15\n17 Dec 2026\nBroom 1 x 150.00\nTotal 150.00\nCash 200.00\nChange 50.00\n",
            d(2026, 12, 17),
            Some("Corner Shop Budget"),
            Some("Broom"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U5",
            "Bakery Store Menu\nReceipt 16\n18 Dec 2026\nPandesal 6 x 10.00\nTotal 60.00\nCash 100.00\nChange 40.00\n",
            d(2026, 12, 18),
            Some("Bakery Store Menu"),
            Some("Pandesal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U6",
            "Tindahan ni Presyo\nResibo\n20 Dis 2026\nSabon 1 x 45.00\nKabuuan 45.00\nBayad 100.00\nSukli 55.00\n",
            d(2026, 12, 20),
            Some("Tindahan ni Presyo"),
            Some("Sabon"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U7",
            "Sari-Sari sa Badyet\nResibo\n21 Dis 2026\nKape 1 x 35.00\nKabuuan 35.00\nBayad 50.00\nSukli 15.00\n",
            d(2026, 12, 21),
            Some("Sari-Sari sa Badyet"),
            Some("Kape"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U8",
            "Kusina ng Menu\nResibo\n22 Dis 2026\nAdobo 1 x 180.00\nKabuuan 180.00\nBayad 200.00\nSukli 20.00\n",
            d(2026, 12, 22),
            Some("Kusina ng Menu"),
            Some("Adobo"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U9",
            "Bakery nina Tantiya\nResibo\n23 Dis 2026\nPandesal 6 x 10.00\nKabuuan 60.00\nBayad 100.00\nSukli 40.00\n",
            d(2026, 12, 23),
            Some("Bakery nina Tantiya"),
            Some("Pandesal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U10",
            "Tindahan ni Quote\nResibo\n24 Dis 2026\nSuka 1 x 85.00\nKabuuan 85.00\nBayad 100.00\nSukli 15.00\n",
            d(2026, 12, 24),
            Some("Tindahan ni Quote"),
            Some("Suka"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U11",
            "Tindahan Store Badyet\nResibo\n25 Dis 2026\nAsukal 1 x 60.00\nKabuuan 60.00\nBayad 100.00\nSukli 40.00\n",
            d(2026, 12, 25),
            Some("Tindahan Store Badyet"),
            Some("Asukal"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U12",
            "Tindahan ng Sweldo\nResibo\n26 Dis 2026\nMantika 1 x 75.00\nKabuuan 75.00\nBayad 100.00\nSukli 25.00\n",
            d(2026, 12, 26),
            Some("Tindahan ng Sweldo"),
            Some("Mantika"),
            Some(ShelfKind::Receipts),
            None,
        ),
        paper(
            "U13",
            "Summit Timber Quotation\n16 Dec 2026\nOak plank 5 x 200.00\nTotal 1,000.00\n",
            d(2026, 12, 16),
            Some("Summit Timber"),
            None,
            None,
            None,
        ),
        paper(
            "U14",
            "Kasayahan Catering Quotation\n17 Dec 2026\nParty tray 2 x 1,500.00\nTotal 3,000.00\n",
            d(2026, 12, 17),
            Some("Kasayahan Catering"),
            None,
            None,
            None,
        ),
        paper(
            "U15",
            "Harbor Bank Credit Card Statement\nStatement date 18 Dec 2026\nTotal amount due 2,000.00\nPayment due date 5 Jan 2027\n",
            d(2026, 12, 18),
            Some("Harbor Bank"),
            None,
            Some(ShelfKind::Bills),
            Some(d(2027, 1, 5)),
        ),
        paper(
            "U16",
            "Tindahan ni Badyet Receipt 21\n19 Dec 2026\nBigas 1 x 55.00\nTotal 55.00\nCash 100.00\nChange 45.00\n",
            d(2026, 12, 19),
            Some("Tindahan ni Badyet"),
            Some("Bigas"),
            Some(ShelfKind::Receipts),
            None,
        ),
    ]
}

#[derive(Default)]
struct Score {
    right: usize,
    empty: usize,
    wrong: usize,
    mismatches: Vec<String>,
}

impl Score {
    fn optional(
        &mut self,
        paper: &str,
        field: &str,
        got: Option<&str>,
        want: Option<&str>,
        alts: &[Option<&str>],
        empty_is_not_wrong: bool,
    ) {
        if got == want || alts.iter().flatten().any(|alt| Some(*alt) == got) {
            self.right += 1;
            return;
        }
        let kind = if got.is_none() && want.is_some() && empty_is_not_wrong {
            self.empty += 1;
            "EMPTY"
        } else {
            self.wrong += 1;
            "WRONG"
        };
        self.mismatches.push(format!(
            "{paper} {field}: {kind} got {got:?}, want {want:?} alts {alts:?}"
        ));
    }
}

fn score_papers(papers: &[Paper]) -> (Score, Score, Score, Score, Score) {
    let mut store = Score::default();
    let mut item = Score::default();
    let mut date = Score::default();
    let mut shelf = Score::default();
    let mut reminder = Score::default();
    for p in papers {
        let got: Suggestion = suggest(input("scan.jpg", p.text));
        store.optional(
            p.name,
            "store",
            got.store.as_deref(),
            p.want_store,
            &[p.want_store_alt],
            true,
        );
        if p.allow_item_none && got.item.is_none() {
            item.right += 1;
        } else {
            item.optional(
                p.name,
                "item",
                got.item.as_deref(),
                p.want_item,
                &[p.want_item_alt, p.want_item_alt2],
                true,
            );
        }
        if got.date == p.want_date {
            date.right += 1;
        } else {
            date.wrong += 1;
            date.mismatches.push(format!(
                "{} date: WRONG got {:?}, want {:?}",
                p.name, got.date, p.want_date
            ));
        }
        let got_shelf = got.shelf.map(ShelfKind::folder_name);
        let want_shelf = p.want_shelf.map(ShelfKind::folder_name);
        let shelf_alt = p.want_shelf_alt.map(ShelfKind::folder_name);
        shelf.optional(p.name, "drawer", got_shelf, want_shelf, &[shelf_alt], true);
        let got_reminder = got.reminder.as_ref().map(|r| r.date);
        let got_reminder_text = got_reminder.map(|date| date.to_string());
        let want_reminder_text = p.want_reminder.map(|date| date.to_string());
        reminder.optional(
            p.name,
            "reminder",
            got_reminder_text.as_deref(),
            want_reminder_text.as_deref(),
            &[],
            true,
        );
    }
    (store, item, date, shelf, reminder)
}

fn check_suite(label: &str, papers: &[Paper]) -> bool {
    let (store, item, date, shelf, reminder) = score_papers(papers);
    println!("=== {label} ===");
    for (name, score) in [
        ("shop", &store),
        ("item", &item),
        ("date", &date),
        ("drawer", &shelf),
        ("remember", &reminder),
    ] {
        println!(
            "{name}: right {} empty {} wrong {}",
            score.right, score.empty, score.wrong
        );
        for line in &score.mismatches {
            println!("  {line}");
        }
    }
    store.mismatches.len()
        + item.mismatches.len()
        + date.mismatches.len()
        + shelf.mismatches.len()
        + reminder.mismatches.len()
        == 0
}

#[test]
fn heldout_three_papers_match_expected_fields() {
    assert!(
        check_suite("heldout3", &heldout_three()),
        "heldout3 had mismatches; see printed table above"
    );
}

#[test]
fn new_twenty_five_papers_match_expected_fields() {
    assert!(
        check_suite("new25", &new_twenty_five()),
        "new25 had mismatches; see printed table above"
    );
}

#[test]
fn heldout_four_papers_match_expected_fields() {
    assert!(
        check_suite("heldout4", &heldout_four()),
        "heldout4 had mismatches; see printed table above"
    );
}

#[test]
fn new_twenty_five_traps_match_expected_fields() {
    assert!(
        check_suite("new25traps", &new_twenty_five_traps()),
        "new25traps had mismatches; see printed table above"
    );
}

#[test]
fn heldout_five_papers_match_expected_fields() {
    assert!(
        check_suite("heldout5", &heldout_five()),
        "heldout5 had mismatches; see printed table above"
    );
}

#[test]
fn new_twenty_five_shop_traps_match_expected_fields() {
    assert!(
        check_suite("new25shops", &new_twenty_five_shop_traps()),
        "new25shops had mismatches; see printed table above"
    );
}

#[test]
fn heldout_seven_gaps_match_expected_fields() {
    let v1 = suggest(input(
        "scan.jpg",
        "Bakery ng Bayan\nResibo Blg. 310\n18 Dis 2026\nEnsaymada 6 piraso 210.00\nKabuuan 210.00\nBayad 300.00\nSukli 90.00\n",
    ));
    let v2 = suggest(input(
        "scan.jpg",
        "Summit Internet Statement\n22 Dec 2026\nTotal due 1,299.00\nDue on 6 Jan 2027\n",
    ));
    let v4 = suggest(input(
        "scan.jpg",
        "MENU\nReceipt 118\n19 Dec 2026\nPasta 1 240.00\nTotal 240.00\nCash 240.00\n",
    ));
    let v8 = suggest(input(
        "scan.jpg",
        "Palm Court Residences\nBilling Notice\n1 Jan 2027\nAssociation dues 2,500.00\nPayable until 10 Jan 2027\n",
    ));
    assert_eq!(v1.date, d(2026, 12, 18), "V1: {v1:?}");
    assert_eq!(v1.shelf, Some(ShelfKind::Receipts), "V1: {v1:?}");
    assert_eq!(v1.store.as_deref(), Some("Bakery ng Bayan"), "V1: {v1:?}");
    assert_eq!(v1.item.as_deref(), Some("Ensaymada"), "V1: {v1:?}");
    assert_eq!(v2.date, d(2026, 12, 22), "V2: {v2:?}");
    assert_eq!(v2.shelf, Some(ShelfKind::Bills), "V2: {v2:?}");
    assert_eq!(v2.store.as_deref(), Some("Summit Internet"), "V2: {v2:?}");
    assert_eq!(
        v2.reminder.as_ref().map(|reminder| reminder.date),
        Some(d(2027, 1, 6)),
        "V2: {v2:?}"
    );
    assert_eq!(v4.shelf, Some(ShelfKind::Receipts), "V4: {v4:?}");
    assert_eq!(
        v4.store, None,
        "V4: a menu-only heading stays blank: {v4:?}"
    );
    assert_eq!(v4.item.as_deref(), Some("Pasta"), "V4: {v4:?}");
    assert_eq!(v8.date, d(2027, 1, 1), "V8: {v8:?}");
    assert_eq!(v8.shelf, Some(ShelfKind::Bills), "V8: {v8:?}");
    assert_eq!(
        v8.store.as_deref(),
        Some("Palm Court Residences"),
        "V8: {v8:?}"
    );
    assert_eq!(
        v8.reminder.as_ref().map(|reminder| reminder.date),
        Some(d(2027, 1, 10)),
        "V8: {v8:?}"
    );
}

#[test]
fn heldout_six_papers_match_expected_fields() {
    assert!(
        check_suite("heldout6", &heldout_six()),
        "heldout6 had mismatches; see printed table above"
    );
}

#[test]
fn new_sixteen_shop_name_traps_match_expected_fields() {
    assert!(
        check_suite("new16names", &new_sixteen_shop_name_traps()),
        "new16names had mismatches; see printed table above"
    );
}
